//! The structural state machine behind `parse()`, `events()`, and
//! `StreamingParser`.
//!
//! [`Machine::step`] reads one token, updates the stack of open constructs
//! and the definitions in scope, and reports what happened to a [`Sink`]:
//! the tree builder for `parse()`, an event queue for the other two.
//!
//! # Where meaning comes from
//!
//! A control sequence takes arguments only if a definition in scope says so.
//! The machine recognizes the names that make up TeX's and LaTeX's
//! definition, grouping, and environment mechanism (`\def` and its variants,
//! `\newcommand`, `\newenvironment`, `\global`, `\begingroup`, `\begin`), and
//! `\verb` and `verbatim`, which change how the characters after them are
//! tokenized. It has no list of other commands: `\section` without a
//! definition is a control sequence followed by a group.

use crate::ast::{ArgKind, Severity, Span, is_control_word};
use crate::tokenize::{Incomplete, Lexer, Tok, is_blank};
use std::collections::HashMap;
use std::fmt;

/// TeX's own limit ("TeX capacity exceeded, sorry [grouping levels=255]").
/// Deeper braces, environments, and calls stay flat text, which bounds
/// recursion over the tree.
pub(crate) const MAX_NESTING: usize = 255;

/// What a definition says about the arguments a use takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MacroInfo {
    /// Mandatory arguments, not counting the optional one.
    pub(crate) mandatory: u8,
    pub(crate) has_optional_leading: bool,
}

#[cfg(feature = "package-resolve")]
pub(crate) type Definitions = HashMap<String, MacroInfo>;

/// Receives the parts of the input in source order. The string arguments of
/// all calls, with the delimiters they imply, concatenate to the input.
pub(crate) trait Sink<'s> {
    fn text(&mut self, text: &'s str, span: Span);
    fn comment(&mut self, text: &'s str, span: Span);
    fn ignored(&mut self, text: &'s str, span: Span);
    fn par_break(&mut self, text: &'s str, span: Span);
    fn math(&mut self, display: bool, source: &'s str, span: Span);
    fn align_tab(&mut self, span: Span);
    fn tie(&mut self, span: Span);
    fn control(&mut self, name: &'s str, span: Span);
    fn verb(&mut self, verb: Verb<'s>, span: Span);
    fn verbatim(&mut self, text: &'s str, span: Span);
    fn open_group(&mut self, start: usize);
    fn close_group(&mut self, closed: bool, end: usize);
    fn open_command(&mut self, name: &'s str, start: usize);
    fn close_command(&mut self, end: usize);
    fn open_argument(&mut self, kind: ArgKind, start: usize);
    fn close_argument(&mut self, kind: ArgKind, closed: bool, end: usize);
    fn open_environment(&mut self, name: &'s str, space: &'s str, defined: bool, start: usize);
    /// `end` is the name and the space before it, `None` if `\end` is missing.
    fn close_environment(&mut self, end: Option<(&'s str, &'s str)>, end_pos: usize);
    fn diagnostic(
        &mut self,
        severity: Severity,
        code: &'static str,
        message: fmt::Arguments<'_>,
        span: Span,
    );
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Verb<'s> {
    pub(crate) space: &'s str,
    pub(crate) star: bool,
    pub(crate) delim: char,
    pub(crate) content: &'s str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Definer {
    /// `\newcommand` and relatives.
    Command {
        provide: bool,
    },
    /// `\def` and relatives.
    Tex {
        global: bool,
    },
    Environment,
}

/// Whether `name` makes a definition, as opposed to using one.
#[cfg(feature = "rescribe")]
pub(crate) fn is_definer(name: &str) -> bool {
    definer(name).is_some()
}

fn definer(name: &str) -> Option<Definer> {
    Some(match name {
        "newcommand" | "renewcommand" => Definer::Command { provide: false },
        "providecommand" => Definer::Command { provide: true },
        "def" | "edef" => Definer::Tex { global: false },
        "gdef" | "xdef" => Definer::Tex { global: true },
        "newenvironment" | "renewenvironment" => Definer::Environment,
        _ => return None,
    })
}

/// The next thing a call takes, in the order it takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Star,
    /// The argument count of a definition.
    Count,
    /// The default value in a definition.
    Default,
    Optional,
    Mandatory,
    /// The name being defined, as `\name` or `{\name}`.
    Target,
    /// The name being defined by `\def`, always `\name`.
    TexTarget,
    EnvironmentName,
    /// `\def`'s parameter text.
    Parameters,
    /// A definition body in braces or, except for `\def`, a single token.
    Body,
}

#[derive(Debug)]
struct Definition {
    definer: Definer,
    name: Option<String>,
    /// The name argument has something in it besides one name. An `@` name
    /// ends up here, since `@` isn't a letter: defining its first part would
    /// change an unrelated command.
    invalid_name: bool,
    count: String,
    has_default: bool,
    parameters: u8,
    /// The parameter text is more than `#1#2...`, so a use's arguments can't
    /// be found by counting.
    delimited: bool,
}

#[derive(Debug)]
struct Call {
    start: usize,
    /// In reverse order.
    wants: Vec<Want>,
    definition: Option<Definition>,
    is_environment: bool,
}

#[derive(Debug)]
enum FrameKind {
    Group,
    /// `\begingroup`, which scopes definitions but isn't a node.
    SemiSimple,
    Environment {
        name: String,
    },
    Call(Call),
    Argument {
        kind: ArgKind,
        want: Want,
    },
}

#[derive(Debug)]
struct Frame {
    kind: FrameKind,
    start: usize,
    commands_mark: usize,
    environments_mark: usize,
}

/// Definitions with TeX's save stack: a frame restores what it changed, and
/// a global assignment discards the values saved for that name.
#[derive(Debug, Default)]
struct Scopes {
    current: HashMap<String, (MacroInfo, usize)>,
    saved: Vec<(String, Option<(MacroInfo, usize)>)>,
}

impl Scopes {
    fn get(&self, name: &str) -> Option<MacroInfo> {
        self.current.get(name).map(|(info, _)| *info)
    }

    fn define(&mut self, name: String, info: MacroInfo, level: usize) {
        if level > 0 {
            let old = self.current.get(&name).copied();
            if old.is_none_or(|(_, old_level)| old_level != level) {
                self.saved.push((name.clone(), old));
            }
        }
        self.current.insert(name, (info, level));
    }

    fn restore(&mut self, mark: usize) {
        for (name, old) in self.saved.drain(mark..).rev() {
            let is_global = self
                .current
                .get(&name)
                .is_some_and(|(_, level)| *level == 0);
            match old {
                _ if is_global => {}
                Some(old) => {
                    self.current.insert(name, old);
                }
                None => {
                    self.current.remove(&name);
                }
            }
        }
    }

    #[cfg(feature = "package-resolve")]
    fn into_global(self) -> Definitions {
        self.current
            .into_iter()
            .map(|(name, (info, _))| (name, info))
            .collect()
    }
}

#[derive(Debug)]
pub(crate) struct Machine {
    lexer: Lexer,
    /// Offset of the window in the whole input.
    base: usize,
    stack: Vec<Frame>,
    commands: Scopes,
    environments: Scopes,
    /// Open nodes: every frame but `SemiSimple` and an environment's call.
    nesting: usize,
    /// Open `{` in `stack`.
    braces: usize,
    /// Open `{` kept as text because of `MAX_NESTING`.
    flat_braces: usize,
    /// Open arguments. TeX has tokenized those before `\verb` can act.
    arguments: usize,
    /// Open definition bodies. Their contents don't have to balance.
    bodies: usize,
    open_environments: HashMap<String, usize>,
    /// Whitespace and comments read since the innermost call's last argument.
    pending: Vec<(bool, Span)>,
    /// Lexer state after the innermost call's last argument.
    resume: Lexer,
    /// `\global` was read and applies to the next definition.
    global: bool,
    /// The closing `\end{...}` when the next token is a verbatim body.
    verbatim: Option<&'static str>,
}

impl Machine {
    pub(crate) fn new() -> Self {
        Self::with_lexer(Lexer::new())
    }

    fn with_lexer(lexer: Lexer) -> Self {
        Machine {
            lexer,
            base: 0,
            stack: Vec::new(),
            commands: Scopes::default(),
            environments: Scopes::default(),
            nesting: 0,
            braces: 0,
            flat_braces: 0,
            arguments: 0,
            bodies: 0,
            open_environments: HashMap::new(),
            pending: Vec::new(),
            resume: lexer,
            global: false,
            verbatim: None,
        }
    }

    #[cfg(feature = "package-resolve")]
    pub(crate) fn for_package() -> Self {
        Self::with_lexer(Lexer::for_package())
    }

    #[cfg(feature = "package-resolve")]
    pub(crate) fn seed(&mut self, commands: Definitions, environments: Definitions) {
        for (name, info) in commands {
            self.commands.define(name, info, 0);
        }
        for (name, info) in environments {
            self.environments.define(name, info, 0);
        }
    }

    /// The definitions in effect at the end of the input.
    #[cfg(feature = "package-resolve")]
    pub(crate) fn into_definitions(self) -> (Definitions, Definitions) {
        (self.commands.into_global(), self.environments.into_global())
    }

    /// How much of the window will not be read again.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn consumed(&self) -> usize {
        match self.stack.last() {
            Some(Frame {
                kind: FrameKind::Call(_),
                ..
            }) => self.resume.pos,
            _ => self.lexer.pos,
        }
    }

    /// Drops the first `n` bytes of the window; `n` is at most `consumed()`.
    #[cfg(feature = "reader-batch")]
    pub(crate) fn advance_window(&mut self, n: usize) {
        self.base += n;
        self.lexer.pos -= n;
        self.resume.pos = self.resume.pos.saturating_sub(n);
    }

    /// Reads one token from the window. `Ok(false)` means the input has
    /// ended and everything open has been closed. On `Incomplete` nothing has
    /// been reported or changed.
    pub(crate) fn step<'s, S: Sink<'s>>(
        &mut self,
        src: &'s str,
        eof: bool,
        sink: &mut S,
    ) -> Result<bool, Incomplete> {
        let before = self.lexer;
        let result = self.advance(src, eof, sink);
        if result.is_err() {
            self.lexer = before;
        }
        result
    }

    fn advance<'s, S: Sink<'s>>(
        &mut self,
        src: &'s str,
        eof: bool,
        sink: &mut S,
    ) -> Result<bool, Incomplete> {
        if let Some(Frame {
            kind: FrameKind::Call(call),
            ..
        }) = self.stack.last()
        {
            match call.wants.last() {
                Some(&want) => self.next_argument(want, src, eof, sink)?,
                None => self.finish_call(sink),
            }
            return Ok(true);
        }
        if let Some(end) = self.verbatim {
            // A line at a time, so that a long body needn't be in memory.
            let start = self.lexer.pos;
            let rest = &src[start..];
            let line = rest.find('\n').map(|i| i + 1);
            let len = match (rest[..line.unwrap_or(rest.len())].find(end), line) {
                (Some(len), _) => {
                    self.verbatim = None;
                    len
                }
                (None, Some(len)) => len,
                (None, None) if eof => {
                    self.verbatim = None;
                    rest.len()
                }
                (None, None) => return Err(Incomplete),
            };
            self.lexer.jump(start + len);
            if len > 0 {
                sink.verbatim(&src[start..start + len], self.span_from(start));
            }
            return Ok(true);
        }

        let before = self.lexer;
        let Some(tok) = self.lexer.next(src, eof)? else {
            let end = self.base + self.lexer.pos;
            while !self.stack.is_empty() {
                self.close_unclosed(end, sink);
            }
            return Ok(false);
        };
        let span = self.span_from(before.pos);

        if self.top_argument() == Some(Want::Parameters) {
            match tok {
                Tok::GroupOpen | Tok::GroupClose | Tok::ParBreak(_) => {
                    self.lexer = before;
                    self.close_argument(true, span.start, sink);
                    return Ok(true);
                }
                Tok::Ignored(_) | Tok::Comment(_) => {}
                Tok::Parameter(s) => self.declare_parameter(s),
                _ => self.definition_mut(|d| d.delimited = true),
            }
        }

        let may_be_in_name = match (self.top_argument(), tok) {
            (_, Tok::Ignored(_) | Tok::Comment(_) | Tok::GroupClose) => true,
            (Some(Want::Target), Tok::Text(s)) => s.trim_ascii().is_empty(),
            (Some(Want::Target), Tok::ControlSequence(_)) => true,
            (Some(Want::EnvironmentName), Tok::Text(_)) => true,
            (Some(Want::Target | Want::EnvironmentName), _) => false,
            _ => true,
        };
        if !may_be_in_name {
            self.definition_mut(|d| d.invalid_name = true);
        }

        let had_global = std::mem::take(&mut self.global);
        self.global = had_global
            && match tok {
                Tok::Ignored(_) | Tok::Comment(_) => true,
                Tok::Text(s) => s.trim_ascii().is_empty(),
                Tok::ControlSequence(name) => matches!(name, "long" | "outer" | "protected"),
                _ => false,
            };

        // TeX looks for `]` before it knows about math, so only braces protect
        // one.
        let is_in_brackets = self.flat_braces == 0
            && matches!(
                self.stack.last(),
                Some(Frame {
                    kind: FrameKind::Argument {
                        kind: ArgKind::Bracket,
                        ..
                    },
                    ..
                })
            );
        if is_in_brackets {
            let source = &src[before.pos..self.lexer.pos];
            let is_math = matches!(
                tok,
                Tok::MathInline(_) | Tok::MathDisplay(_) | Tok::UnclosedMath(_)
            );
            let end = match tok {
                Tok::Text(_) => source.find(']'),
                _ if is_math => unbraced_bracket(source),
                _ => None,
            };
            if let Some(len) = end {
                let text = &source[..len];
                let text_span = Span::new(span.start, span.start + len);
                if is_math {
                    self.warn_unterminated_math(text_span, sink);
                } else {
                    self.capture_text(text);
                }
                if len > 0 {
                    sink.text(text, text_span);
                }
                self.lexer.jump(before.pos + len + 1);
                self.close_argument(true, text_span.end + 1, sink);
                return Ok(true);
            }
        }

        match tok {
            Tok::Text(s) => {
                self.capture_text(s);
                sink.text(s, span);
            }
            Tok::Parameter(s) => {
                if self.bodies == 0 && self.top_argument() != Some(Want::Parameters) {
                    sink.diagnostic(
                        Severity::Warning,
                        "latex::stray-parameter",
                        format_args!("parameter character '#' outside a definition"),
                        span,
                    );
                }
                sink.text(s, span);
            }
            Tok::UnclosedMath(s) => {
                self.warn_unterminated_math(span, sink);
                sink.text(s, span);
            }
            Tok::Ignored(s) => sink.ignored(s, span),
            Tok::Comment(s) => sink.comment(s, span),
            Tok::ParBreak(s) => sink.par_break(s, span),
            Tok::MathInline(s) => sink.math(false, s, span),
            Tok::MathDisplay(s) => sink.math(true, s, span),
            Tok::AlignTab => sink.align_tab(span),
            Tok::Tie => sink.tie(span),
            Tok::GroupOpen => {
                if self.nesting >= MAX_NESTING {
                    if self.flat_braces == 0 {
                        self.warn_nesting(span, sink);
                    }
                    self.flat_braces += 1;
                    sink.text(&src[before.pos..self.lexer.pos], span);
                } else {
                    self.push(FrameKind::Group, span.start);
                    sink.open_group(span.start);
                }
            }
            Tok::GroupClose => {
                if self.flat_braces > 0 {
                    self.flat_braces -= 1;
                    sink.text(&src[before.pos..self.lexer.pos], span);
                } else if self.braces == 0 {
                    sink.diagnostic(
                        Severity::Warning,
                        "latex::unmatched-close",
                        format_args!("'}}' without a matching '{{'"),
                        span,
                    );
                    sink.text(&src[before.pos..self.lexer.pos], span);
                } else {
                    self.close_brace(span, sink);
                }
            }
            Tok::ControlSequence(name) => {
                self.control_sequence(name, span, had_global, src, eof, sink)?;
            }
        }
        Ok(true)
    }

    // ---- control sequences -------------------------------------------------

    fn control_sequence<'s, S: Sink<'s>>(
        &mut self,
        name: &'s str,
        span: Span,
        is_global: bool,
        src: &'s str,
        eof: bool,
        sink: &mut S,
    ) -> Result<(), Incomplete> {
        match self.top_argument() {
            Some(Want::Target) => {
                self.definition_mut(|d| match d.name {
                    Some(_) => d.invalid_name = true,
                    None => d.name = Some(name.to_string()),
                });
                sink.control(name, span);
                return Ok(());
            }
            Some(Want::Parameters) => {
                sink.control(name, span);
                return Ok(());
            }
            _ => {}
        }
        match name {
            "global" => {
                self.global = true;
                sink.control(name, span);
            }
            "long" | "outer" | "protected" => sink.control(name, span),
            "begin" | "end" | "begingroup" | "endgroup" if self.bodies > 0 => {
                sink.control(name, span);
            }
            "begingroup" => {
                self.push(FrameKind::SemiSimple, span.start);
                sink.control(name, span);
            }
            "endgroup" => {
                if matches!(self.stack.last(), Some(f) if matches!(f.kind, FrameKind::SemiSimple)) {
                    self.pop();
                }
                sink.control(name, span);
            }
            "begin" | "end" => match self.environment_name(src, eof)? {
                Some((space, environment)) if name == "begin" => {
                    self.begin_environment(name, space, environment, span, sink);
                }
                Some((space, environment)) => {
                    self.end_environment(name, space, environment, span, sink);
                }
                None => {
                    sink.diagnostic(
                        Severity::Warning,
                        if name == "begin" {
                            "latex::malformed-begin"
                        } else {
                            "latex::malformed-end"
                        },
                        format_args!("malformed \\{name}: missing {{name}}"),
                        span,
                    );
                    sink.control(name, span);
                }
            },
            "verb"
                if self.arguments == 0
                    && self.commands.get(name).is_none()
                    && self.verb(span, src, eof, sink)? => {}
            _ => {
                if let Some(definer) = definer(name) {
                    self.begin_definition(definer, is_global, name, span, sink);
                } else if let Some(info) = self.commands.get(name) {
                    let call = Call {
                        start: span.start,
                        wants: wants_of(info),
                        definition: None,
                        is_environment: false,
                    };
                    self.begin_call(call, name, span, sink);
                } else {
                    self.unresolved(name, span, sink);
                }
            }
        }
        Ok(())
    }

    fn unresolved<'s, S: Sink<'s>>(&mut self, name: &'s str, span: Span, sink: &mut S) {
        sink.diagnostic(
            Severity::Info,
            "latex::unresolved-command",
            format_args!("no definition of '\\{name}' in scope; its arguments are unknown"),
            span,
        );
        sink.control(name, span);
    }

    /// Reads `{name}` after `\begin` or `\end`, with the space before it.
    /// Leaves the lexer alone if there isn't one.
    fn environment_name<'s>(
        &mut self,
        src: &'s str,
        eof: bool,
    ) -> Result<Option<(&'s str, &'s str)>, Incomplete> {
        let mut lexer = self.lexer;
        let space = lexer.skip_after_control_word(src, eof)?;
        let rest = &src[lexer.pos..];
        if !rest.starts_with('{') {
            return if rest.is_empty() && !eof {
                Err(Incomplete)
            } else {
                Ok(None)
            };
        }
        let name = &rest[1..];
        let len = match name.find(['}', '{', '\\', '$', '&', '%', '#', '\n', '\r']) {
            Some(len) => len,
            None if eof => return Ok(None),
            None => return Err(Incomplete),
        };
        if len == 0 || name.as_bytes()[len] != b'}' {
            return Ok(None);
        }
        self.lexer.jump(lexer.pos + len + 2);
        Ok(Some((space, &name[..len])))
    }

    fn begin_environment<'s, S: Sink<'s>>(
        &mut self,
        begin: &'s str,
        space: &'s str,
        name: &'s str,
        span: Span,
        sink: &mut S,
    ) {
        if self.nesting >= MAX_NESTING {
            self.warn_nesting(span, sink);
            self.flat_marker(begin, space, name, span, sink);
            return;
        }
        let info = self.environments.get(name);
        if info.is_none() {
            self.verbatim = match name {
                "verbatim" if self.arguments == 0 => Some("\\end{verbatim}"),
                "verbatim*" if self.arguments == 0 => Some("\\end{verbatim*}"),
                _ => {
                    sink.diagnostic(
                        Severity::Info,
                        "latex::unresolved-environment",
                        format_args!("no definition of environment '{name}' in scope"),
                        self.span_to_here(span.start),
                    );
                    None
                }
            };
        }
        *self.open_environments.entry(name.to_string()).or_default() += 1;
        self.push(
            FrameKind::Environment {
                name: name.to_string(),
            },
            span.start,
        );
        sink.open_environment(name, space, info.is_some(), span.start);
        if let Some(info) = info {
            self.push(
                FrameKind::Call(Call {
                    start: span.start,
                    wants: wants_of(info),
                    definition: None,
                    is_environment: true,
                }),
                span.start,
            );
            self.resume = self.lexer;
        }
    }

    fn end_environment<'s, S: Sink<'s>>(
        &mut self,
        end: &'s str,
        space: &'s str,
        name: &'s str,
        span: Span,
        sink: &mut S,
    ) {
        if !self.open_environments.contains_key(name) {
            sink.diagnostic(
                Severity::Warning,
                "latex::mismatched-end",
                format_args!("\\end{{{name}}} without a matching \\begin"),
                self.span_to_here(span.start),
            );
            self.flat_marker(end, space, name, span, sink);
            return;
        }
        while !matches!(self.stack.last(),
            Some(Frame { kind: FrameKind::Environment { name: open }, .. }) if open == name)
        {
            self.close_unclosed(span.start, sink);
        }
        self.flat_braces = 0;
        self.pop();
        sink.close_environment(Some((name, space)), self.base + self.lexer.pos);
    }

    /// Reports `\begin{name}` or `\end{name}` without structure. `name` is
    /// followed by its `}` in the source.
    fn flat_marker<'s, S: Sink<'s>>(
        &mut self,
        marker: &'s str,
        space: &'s str,
        name: &'s str,
        span: Span,
        sink: &mut S,
    ) {
        sink.control(marker, span);
        let mut at = span.end;
        if !space.is_empty() {
            sink.ignored(space, Span::new(at, at + space.len()));
            at += space.len();
        }
        sink.text("{", Span::new(at, at + 1));
        at += 1;
        sink.text(name, Span::new(at, at + name.len()));
        at += name.len();
        sink.text("}", Span::new(at, at + 1));
    }

    /// Reads the rest of `\verb` up to its closing delimiter. `Ok(false)`
    /// means there is no delimiter on this line.
    fn verb<'s, S: Sink<'s>>(
        &mut self,
        span: Span,
        src: &'s str,
        eof: bool,
        sink: &mut S,
    ) -> Result<bool, Incomplete> {
        let command = span.start - self.base;
        let mut lexer = self.lexer;
        let space = lexer.skip_after_control_word(src, eof)?;
        let rest = &src[lexer.pos..];
        let (star, rest) = match rest.strip_prefix('*') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let delim = match rest.chars().next() {
            None if !eof => return Err(Incomplete),
            None | Some('\n' | '\r') => return Ok(false),
            Some(delim) => delim,
        };
        let start = src.len() - rest.len() + delim.len_utf8();
        let len = match src[start..].find([delim, '\n', '\r']) {
            Some(len) => len,
            None if eof => src.len() - start,
            None => return Err(Incomplete),
        };
        let end = start + len;
        if src[end..].starts_with(delim) {
            self.lexer.jump(end + delim.len_utf8());
            let verb = Verb {
                space,
                star,
                delim,
                content: &src[start..end],
            };
            sink.verb(verb, self.span_from(command));
        } else {
            self.lexer.jump(end);
            let span = self.span_from(command);
            sink.diagnostic(
                Severity::Warning,
                "latex::unterminated-verb",
                format_args!("\\verb ended by end of line"),
                span,
            );
            sink.text(&src[command..end], span);
        }
        Ok(true)
    }

    // ---- calls and arguments -----------------------------------------------

    fn begin_definition<'s, S: Sink<'s>>(
        &mut self,
        definer: Definer,
        is_global: bool,
        name: &'s str,
        span: Span,
        sink: &mut S,
    ) {
        let wants: &[Want] = match definer {
            Definer::Command { .. } => &[
                Want::Body,
                Want::Default,
                Want::Count,
                Want::Target,
                Want::Star,
            ],
            Definer::Tex { .. } => &[Want::Body, Want::Parameters, Want::TexTarget],
            Definer::Environment => &[
                Want::Body,
                Want::Body,
                Want::Default,
                Want::Count,
                Want::EnvironmentName,
                Want::Star,
            ],
        };
        let definer = match definer {
            Definer::Tex { global } => Definer::Tex {
                global: global || is_global,
            },
            other => other,
        };
        let call = Call {
            start: span.start,
            wants: wants.to_vec(),
            definition: Some(Definition {
                definer,
                name: None,
                invalid_name: false,
                count: String::new(),
                has_default: false,
                parameters: 0,
                delimited: false,
            }),
            is_environment: false,
        };
        self.begin_call(call, name, span, sink);
    }

    fn begin_call<'s, S: Sink<'s>>(&mut self, call: Call, name: &'s str, span: Span, sink: &mut S) {
        // An argument nests inside the command.
        if self.nesting + 1 >= MAX_NESTING {
            self.warn_nesting(span, sink);
            sink.control(name, span);
            return;
        }
        sink.open_command(name, span.start);
        self.push(FrameKind::Call(call), span.start);
        self.resume = self.lexer;
    }

    /// Reads one token for the innermost call, which wants `want`. Trivia is
    /// held in `pending`: it belongs to the call only if an argument follows.
    fn next_argument<'s, S: Sink<'s>>(
        &mut self,
        want: Want,
        src: &'s str,
        eof: bool,
        sink: &mut S,
    ) -> Result<(), Incomplete> {
        let before = self.lexer;
        let tok = self.lexer.next(src, eof)?;
        let span = self.span_from(before.pos);
        match tok {
            Some(Tok::Ignored(_)) => {
                self.pending.push((false, span));
                return Ok(());
            }
            Some(Tok::Comment(_)) => {
                self.pending.push((true, span));
                return Ok(());
            }
            Some(Tok::Text(s)) if want != Want::Parameters => {
                let blanks = s
                    .bytes()
                    .take_while(|&b| is_blank(b) || b == b'\n' || b == b'\r')
                    .count();
                if blanks > 0 {
                    self.pending
                        .push((false, Span::new(span.start, span.start + blanks)));
                    if blanks < s.len() {
                        self.lexer.jump(before.pos + blanks);
                    }
                    return Ok(());
                }
            }
            _ => {}
        }

        match (want, tok) {
            (Want::Star, Some(Tok::Text(s))) if s.starts_with('*') => {
                self.lexer.jump(before.pos + 1);
                self.open_argument(ArgKind::Star, want, span.start, src, sink);
                self.close_argument(true, span.start + 1, sink);
            }
            (Want::Count | Want::Default | Want::Optional, Some(Tok::Text(s)))
                if s.starts_with('[') =>
            {
                self.lexer.jump(before.pos + 1);
                self.open_argument(ArgKind::Bracket, want, span.start, src, sink);
            }
            (Want::Parameters, Some(tok))
                if !matches!(tok, Tok::GroupOpen | Tok::GroupClose | Tok::ParBreak(_)) =>
            {
                self.lexer = before;
                self.open_argument(ArgKind::Parameters, want, span.start, src, sink);
            }
            (Want::Star | Want::Count | Want::Default | Want::Optional | Want::Parameters, _) => {
                self.lexer = before;
                self.satisfied();
            }
            (
                Want::Mandatory | Want::Body | Want::Target | Want::EnvironmentName,
                Some(Tok::GroupOpen),
            ) => {
                self.open_argument(ArgKind::Brace, want, span.start, src, sink);
            }
            (Want::Target | Want::TexTarget, Some(Tok::ControlSequence(name))) => {
                let rest = &src[self.lexer.pos..];
                let len = at_name_rest(name, rest);
                if len == rest.len() && !eof {
                    return Err(Incomplete);
                }
                self.open_argument(ArgKind::Token, want, span.start, src, sink);
                self.definition_mut(|d| {
                    d.name = Some(name.to_string());
                    d.invalid_name = len > 0;
                });
                sink.control(name, span);
                let end = span.end + len;
                if len > 0 {
                    sink.text(&rest[..len], Span::new(span.end, end));
                    self.lexer.jump(self.lexer.pos + len);
                }
                self.close_argument(true, end, sink);
            }
            // An active character can be defined like a control sequence.
            (Want::Target | Want::TexTarget, Some(Tok::Tie)) => {
                self.tie_argument(want, span, src, sink);
            }
            (Want::Mandatory | Want::Body, Some(tok)) if self.takes_token(want) => match tok {
                Tok::Text(s) if s.starts_with(']') && self.call_is_in_brackets() => {
                    self.missing_argument(span, sink);
                }
                Tok::Text(s) => {
                    let len = s.chars().next().map_or(0, char::len_utf8);
                    self.token_argument(want, &s[..len], before.pos, src, sink);
                }
                Tok::Tie => self.tie_argument(want, span, src, sink),
                Tok::Parameter(s) => self.token_argument(want, s, before.pos, src, sink),
                Tok::MathInline(s) | Tok::MathDisplay(s) => {
                    self.open_argument(ArgKind::Token, want, span.start, src, sink);
                    sink.math(matches!(tok, Tok::MathDisplay(_)), s, span);
                    self.close_argument(true, span.end, sink);
                }
                Tok::ControlSequence(name) if !matches!(name, "begin" | "end") => {
                    self.open_argument(ArgKind::Token, want, span.start, src, sink);
                    // TeX takes this one token, not the token's own arguments.
                    match self.commands.get(name) {
                        Some(info) if info.mandatory == 0 && !info.has_optional_leading => {
                            sink.open_command(name, span.start);
                            sink.close_command(span.end);
                        }
                        Some(_) => sink.control(name, span),
                        None => self.unresolved(name, span, sink),
                    }
                    self.close_argument(true, span.end, sink);
                }
                _ => self.missing_argument(span, sink),
            },
            _ => self.missing_argument(span, sink),
        }
        Ok(())
    }

    /// Whether `want` accepts a single token. `\def` needs a braced body.
    fn takes_token(&self, want: Want) -> bool {
        want == Want::Mandatory
            || !matches!(self.stack.last(),
                Some(Frame { kind: FrameKind::Call(Call { definition: Some(d), .. }), .. })
                    if matches!(d.definer, Definer::Tex { .. }))
    }

    /// Whether `]` ends the argument that contains the innermost call.
    fn call_is_in_brackets(&self) -> bool {
        matches!(
            self.stack.iter().rev().nth(1),
            Some(Frame {
                kind: FrameKind::Argument {
                    kind: ArgKind::Bracket,
                    ..
                },
                ..
            })
        )
    }

    fn token_argument<'s, S: Sink<'s>>(
        &mut self,
        want: Want,
        text: &'s str,
        pos: usize,
        src: &'s str,
        sink: &mut S,
    ) {
        let start = self.base + pos;
        self.lexer.jump(pos + text.len());
        self.open_argument(ArgKind::Token, want, start, src, sink);
        sink.text(text, Span::new(start, start + text.len()));
        self.close_argument(true, start + text.len(), sink);
    }

    fn tie_argument<'s, S: Sink<'s>>(
        &mut self,
        want: Want,
        span: Span,
        src: &'s str,
        sink: &mut S,
    ) {
        self.open_argument(ArgKind::Token, want, span.start, src, sink);
        sink.tie(span);
        self.close_argument(true, span.end, sink);
    }

    fn missing_argument<'s, S: Sink<'s>>(&mut self, at: Span, sink: &mut S) {
        self.warn_unless_body(
            "latex::missing-argument",
            format_args!("expected an argument, found none"),
            at,
            sink,
        );
        if let Some(Frame {
            kind: FrameKind::Call(call),
            ..
        }) = self.stack.last_mut()
        {
            call.wants.clear();
            call.definition = None;
        }
    }

    fn open_argument<'s, S: Sink<'s>>(
        &mut self,
        kind: ArgKind,
        want: Want,
        start: usize,
        src: &'s str,
        sink: &mut S,
    ) {
        for (is_comment, span) in std::mem::take(&mut self.pending) {
            let range = span.start - self.base..span.end - self.base;
            if is_comment {
                sink.comment(&src[range.start + 1..range.end], span);
            } else {
                sink.ignored(&src[range], span);
            }
        }
        if want == Want::Default {
            self.definition_mut(|d| d.has_default = true);
        }
        self.push(FrameKind::Argument { kind, want }, start);
        sink.open_argument(kind, start);
    }

    fn close_argument<'s, S: Sink<'s>>(&mut self, closed: bool, end: usize, sink: &mut S) {
        if let Some(FrameKind::Argument { kind, .. }) = self.pop() {
            sink.close_argument(kind, closed, end);
            self.satisfied();
            self.resume = self.lexer;
        }
    }

    /// The innermost call has what it wanted, or can do without it.
    fn satisfied(&mut self) {
        if let Some(Frame {
            kind: FrameKind::Call(call),
            ..
        }) = self.stack.last_mut()
        {
            call.wants.pop();
        }
    }

    /// Ends the innermost call after its last argument; what was read past
    /// that is read again.
    fn finish_call<'s, S: Sink<'s>>(&mut self, sink: &mut S) {
        self.lexer = self.resume;
        self.pending.clear();
        self.pop_call(self.base + self.resume.pos, sink);
    }

    fn pop_call<'s, S: Sink<'s>>(&mut self, end: usize, sink: &mut S) {
        let Some(FrameKind::Call(call)) = self.pop() else {
            return;
        };
        if !call.is_environment {
            sink.close_command(end);
        }
        if call.wants.is_empty()
            && let Some(definition) = call.definition
        {
            self.define(definition, Span::new(call.start, end), sink);
        }
    }

    fn define<'s, S: Sink<'s>>(&mut self, definition: Definition, span: Span, sink: &mut S) {
        let name = match definition.name {
            Some(name) if !definition.invalid_name => name,
            _ => {
                self.warn_unless_body(
                    "latex::invalid-name",
                    match definition.definer {
                        Definer::Environment => {
                            format_args!("nothing defined: the environment name isn't plain text")
                        }
                        _ => format_args!("nothing defined: the name isn't one control sequence"),
                    },
                    span,
                    sink,
                );
                return;
            }
        };
        let count = definition.count.trim_ascii().parse::<u8>().unwrap_or(0);
        // LaTeX rejects counts above 9.
        let count = count.min(9);
        let info = match definition.definer {
            Definer::Tex { .. } => MacroInfo {
                mandatory: if definition.delimited {
                    0
                } else {
                    definition.parameters
                },
                has_optional_leading: false,
            },
            _ => MacroInfo {
                mandatory: count.saturating_sub(u8::from(definition.has_default)),
                has_optional_leading: definition.has_default,
            },
        };
        if definition.delimited {
            sink.diagnostic(
                Severity::Info,
                "latex::delimited-parameters",
                format_args!("arguments of '\\{name}' are delimited and stay in the text"),
                span,
            );
        }
        // Inside a body a definition only runs when the outer macro is used.
        let is_global =
            matches!(definition.definer, Definer::Tex { global: true }) && self.bodies == 0;
        let level = if is_global { 0 } else { self.stack.len() };
        match definition.definer {
            Definer::Environment => self.environments.define(name, info, level),
            Definer::Command { provide: true } if self.commands.get(&name).is_some() => {}
            _ => self.commands.define(name, info, level),
        }
    }

    fn definition_mut(&mut self, f: impl FnOnce(&mut Definition)) {
        let call = self
            .stack
            .iter_mut()
            .rev()
            .find_map(|frame| match &mut frame.kind {
                FrameKind::Call(call) => Some(call),
                _ => None,
            });
        if let Some(definition) = call.and_then(|call| call.definition.as_mut()) {
            f(definition);
        }
    }

    fn capture_text(&mut self, text: &str) {
        match self.top_argument() {
            Some(Want::Count) => self.definition_mut(|d| d.count.push_str(text)),
            Some(Want::EnvironmentName) => self.definition_mut(|d| {
                d.name.get_or_insert_default().push_str(text);
            }),
            _ => {}
        }
    }

    fn declare_parameter(&mut self, text: &str) {
        let hashes = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let is_own = u32::try_from(self.bodies)
            .ok()
            .and_then(|depth| 1usize.checked_shl(depth))
            == Some(hashes);
        let digit = text[hashes..].parse::<u8>().ok();
        self.definition_mut(|d| match digit {
            Some(n) if is_own && n == d.parameters + 1 => d.parameters = n,
            _ => d.delimited = true,
        });
    }

    // ---- stack -------------------------------------------------------------

    /// The purpose of the innermost frame if it is an argument.
    fn top_argument(&self) -> Option<Want> {
        match self.stack.last()?.kind {
            FrameKind::Argument { want, .. } => Some(want),
            _ => None,
        }
    }

    fn push(&mut self, kind: FrameKind, start: usize) {
        self.count_frame(&kind, true);
        self.stack.push(Frame {
            kind,
            start,
            commands_mark: self.commands.saved.len(),
            environments_mark: self.environments.saved.len(),
        });
    }

    fn pop(&mut self) -> Option<FrameKind> {
        let frame = self.stack.pop()?;
        self.commands.restore(frame.commands_mark);
        self.environments.restore(frame.environments_mark);
        self.count_frame(&frame.kind, false);
        if let FrameKind::Environment { name } = &frame.kind
            && let Some(open) = self.open_environments.get_mut(name)
        {
            *open -= 1;
            if *open == 0 {
                self.open_environments.remove(name);
            }
        }
        Some(frame.kind)
    }

    fn count_frame(&mut self, kind: &FrameKind, opened: bool) {
        let count = |counter: &mut usize| {
            if opened {
                *counter += 1;
            } else {
                *counter -= 1;
            }
        };
        match kind {
            FrameKind::SemiSimple => return,
            FrameKind::Call(call) if call.is_environment => return,
            FrameKind::Group => count(&mut self.braces),
            FrameKind::Argument { kind, want } => {
                if *kind == ArgKind::Brace {
                    count(&mut self.braces);
                }
                count(&mut self.arguments);
                if matches!(want, Want::Body | Want::Default) {
                    count(&mut self.bodies);
                }
            }
            FrameKind::Environment { .. } | FrameKind::Call(_) => {}
        }
        count(&mut self.nesting);
    }

    /// Handles `}` when a `{` is open, closing what was left open inside it.
    fn close_brace<'s, S: Sink<'s>>(&mut self, span: Span, sink: &mut S) {
        loop {
            match self.stack.last().map(|frame| &frame.kind) {
                Some(FrameKind::Group) => {
                    self.pop();
                    sink.close_group(true, span.end);
                    return;
                }
                Some(FrameKind::Argument {
                    kind: ArgKind::Brace,
                    ..
                }) => {
                    self.close_argument(true, span.end, sink);
                    return;
                }
                Some(_) => self.close_unclosed(span.start, sink),
                None => return,
            }
        }
    }

    /// Closes the innermost frame, whose own closer didn't come before `end`.
    fn close_unclosed<'s, S: Sink<'s>>(&mut self, end: usize, sink: &mut S) {
        // Flat braces are inside the innermost node.
        self.flat_braces = 0;
        let Some(frame) = self.stack.last() else {
            return;
        };
        let span = Span::new(frame.start, end);
        match &frame.kind {
            FrameKind::Group => {
                sink.diagnostic(
                    Severity::Warning,
                    "latex::unterminated-group",
                    format_args!("unterminated group: missing '}}'"),
                    span,
                );
                self.pop();
                sink.close_group(false, end);
            }
            FrameKind::SemiSimple => {
                self.pop();
            }
            FrameKind::Environment { name } => {
                sink.diagnostic(
                    Severity::Warning,
                    "latex::unterminated-environment",
                    format_args!("unterminated environment '{name}': missing \\end"),
                    span,
                );
                self.pop();
                sink.close_environment(None, end);
            }
            FrameKind::Argument { kind, .. } => {
                let has_closer = matches!(kind, ArgKind::Brace | ArgKind::Bracket);
                if has_closer {
                    sink.diagnostic(
                        Severity::Warning,
                        "latex::unterminated-argument",
                        format_args!("unterminated argument"),
                        span,
                    );
                }
                self.close_argument(!has_closer, end, sink);
            }
            FrameKind::Call(_) => self.pop_call(end, sink),
        }
    }

    // ---- helpers -----------------------------------------------------------

    fn span_from(&self, window_start: usize) -> Span {
        Span::new(self.base + window_start, self.base + self.lexer.pos)
    }

    fn span_to_here(&self, start: usize) -> Span {
        Span::new(start, self.base + self.lexer.pos)
    }

    /// Definition bodies are fragments: what is missing there can come from
    /// the place where the macro is used.
    fn warn_unless_body<'s, S: Sink<'s>>(
        &self,
        code: &'static str,
        message: fmt::Arguments<'_>,
        span: Span,
        sink: &mut S,
    ) {
        if self.bodies == 0 {
            sink.diagnostic(Severity::Warning, code, message, span);
        }
    }

    fn warn_unterminated_math<'s, S: Sink<'s>>(&self, span: Span, sink: &mut S) {
        self.warn_unless_body(
            "latex::unterminated-math",
            format_args!("unterminated math: missing '$'"),
            span,
            sink,
        );
    }

    fn warn_nesting<'s, S: Sink<'s>>(&self, span: Span, sink: &mut S) {
        sink.diagnostic(
            Severity::Warning,
            "latex::nesting-limit",
            format_args!("more than {MAX_NESTING} nested groups; kept as text"),
            span,
        );
    }
}

/// How much of `rest` goes on with the name `\name` if `@` is a letter, as in
/// `\my@x` and `\@x`. 0 if `\name` is a name by itself.
fn at_name_rest(name: &str, rest: &str) -> usize {
    if !(name == "@" || is_control_word(name) && rest.starts_with('@')) {
        return 0;
    }
    rest.bytes()
        .take_while(|&b| b == b'@' || b.is_ascii_alphabetic())
        .count()
}

/// The first `]` in `source` that isn't in braces, escaped, or in a comment.
fn unbraced_bracket(source: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut braces = 0usize;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b']' if braces == 0 => return Some(i),
            b'{' => braces += 1,
            b'}' => braces = braces.saturating_sub(1),
            b'\\' => i += 1,
            b'%' => {
                i += source[i..].find(['\n', '\r'])?;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn wants_of(info: MacroInfo) -> Vec<Want> {
    let mut wants = vec![Want::Mandatory; usize::from(info.mandatory)];
    if info.has_optional_leading {
        wants.push(Want::Optional);
    }
    wants
}
