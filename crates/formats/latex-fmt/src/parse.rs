//! `parse()`: builds the tree directly from the structural state machine.

use crate::ast::{Arg, ArgKind, Diagnostic, LatexDoc, Node, Severity, Span};
use crate::structure::{Machine, Sink, Verb};
use std::fmt;

#[cfg(feature = "package-resolve")]
use crate::structure::Definitions;

pub fn parse(input: &str) -> (LatexDoc, Vec<Diagnostic>) {
    run(input, &mut Machine::new())
}

/// Parses with definitions already in effect at the start.
#[cfg(feature = "package-resolve")]
pub(crate) fn parse_seeded(
    input: &str,
    commands: Definitions,
    environments: Definitions,
) -> (LatexDoc, Vec<Diagnostic>) {
    let mut machine = Machine::new();
    machine.seed(commands, environments);
    run(input, &mut machine)
}

/// The commands and environments a `.cls` or `.sty` file leaves defined.
/// Macros are not expanded, so only definitions written out in the file are
/// found.
#[cfg(feature = "package-resolve")]
pub(crate) fn extract_definitions(source: &str) -> (Definitions, Definitions, Vec<Diagnostic>) {
    let mut machine = Machine::for_package();
    let (_, diagnostics) = run(source, &mut machine);
    let (commands, environments) = machine.into_definitions();
    (commands, environments, diagnostics)
}

fn run(input: &str, machine: &mut Machine) -> (LatexDoc, Vec<Diagnostic>) {
    let mut tree = TreeBuilder::default();
    while let Ok(true) = machine.step(input, true, &mut tree) {}
    (LatexDoc { nodes: tree.nodes }, tree.diagnostics)
}

/// An open construct and the finished siblings before it.
struct Open {
    before: Vec<Node>,
    start: usize,
    kind: OpenKind,
}

enum OpenKind {
    Group,
    Argument,
    Command {
        name: String,
        args: Vec<Arg>,
    },
    Environment {
        name: String,
        defined: bool,
        begin_space: String,
        args: Vec<Arg>,
    },
}

#[derive(Default)]
struct TreeBuilder {
    /// Children of the innermost open construct. While that is a command,
    /// these are the comments and ignored space before its next argument.
    nodes: Vec<Node>,
    open: Vec<Open>,
    diagnostics: Vec<Diagnostic>,
}

impl TreeBuilder {
    fn open(&mut self, start: usize, kind: OpenKind) {
        self.open.push(Open {
            before: std::mem::take(&mut self.nodes),
            start,
            kind,
        });
    }

    /// Returns the innermost construct, its children, and its span, and makes
    /// its siblings current again.
    fn close(&mut self, end: usize) -> Option<(OpenKind, Vec<Node>, Span)> {
        let open = self.open.pop()?;
        let children = std::mem::replace(&mut self.nodes, open.before);
        Some((open.kind, children, Span::new(open.start, end)))
    }
}

impl<'s> Sink<'s> for TreeBuilder {
    fn text(&mut self, text: &'s str, span: Span) {
        if let Some(Node::Text { value, span: last }) = self.nodes.last_mut() {
            value.push_str(text);
            last.end = span.end;
        } else {
            self.nodes.push(Node::Text {
                value: text.to_string(),
                span,
            });
        }
    }

    fn comment(&mut self, text: &'s str, span: Span) {
        self.nodes.push(Node::Comment {
            value: text.to_string(),
            span,
        });
    }

    fn ignored(&mut self, text: &'s str, span: Span) {
        self.nodes.push(Node::IgnoredSpace {
            value: text.to_string(),
            span,
        });
    }

    fn par_break(&mut self, text: &'s str, span: Span) {
        self.nodes.push(Node::ParBreak {
            value: text.to_string(),
            span,
        });
    }

    fn math(&mut self, display: bool, source: &'s str, span: Span) {
        let source = source.to_string();
        self.nodes.push(if display {
            Node::MathDisplay { source, span }
        } else {
            Node::MathInline { source, span }
        });
    }

    fn align_tab(&mut self, span: Span) {
        self.nodes.push(Node::AlignTab { span });
    }

    fn tie(&mut self, span: Span) {
        self.nodes.push(Node::Tie { span });
    }

    fn control(&mut self, name: &'s str, span: Span) {
        self.nodes.push(Node::ControlSymbol {
            name: name.to_string(),
            span,
        });
    }

    fn verb(&mut self, verb: Verb<'s>, span: Span) {
        self.nodes.push(Node::Verb {
            space: verb.space.to_string(),
            star: verb.star,
            delim: verb.delim,
            content: verb.content.to_string(),
            span,
        });
    }

    fn verbatim(&mut self, text: &'s str, span: Span) {
        if let Some(Node::Verbatim { value, span: last }) = self.nodes.last_mut() {
            value.push_str(text);
            last.end = span.end;
        } else {
            self.nodes.push(Node::Verbatim {
                value: text.to_string(),
                span,
            });
        }
    }

    fn open_group(&mut self, start: usize) {
        self.open(start, OpenKind::Group);
    }

    fn close_group(&mut self, closed: bool, end: usize) {
        if let Some((_, body, span)) = self.close(end) {
            self.nodes.push(Node::Group { body, closed, span });
        }
    }

    fn open_command(&mut self, name: &'s str, start: usize) {
        self.open(
            start,
            OpenKind::Command {
                name: name.to_string(),
                args: Vec::new(),
            },
        );
    }

    fn close_command(&mut self, end: usize) {
        if let Some((OpenKind::Command { name, args }, _, span)) = self.close(end) {
            self.nodes.push(Node::Command { name, args, span });
        }
    }

    fn open_argument(&mut self, _kind: ArgKind, start: usize) {
        self.open(start, OpenKind::Argument);
    }

    fn close_argument(&mut self, kind: ArgKind, closed: bool, end: usize) {
        let Some((_, nodes, span)) = self.close(end) else {
            return;
        };
        let arg = Arg {
            before: std::mem::take(&mut self.nodes),
            kind,
            nodes,
            closed,
            span,
        };
        if let Some(OpenKind::Command { args, .. } | OpenKind::Environment { args, .. }) =
            self.open.last_mut().map(|open| &mut open.kind)
        {
            args.push(arg);
        }
    }

    fn open_environment(&mut self, name: &'s str, space: &'s str, defined: bool, start: usize) {
        self.open(
            start,
            OpenKind::Environment {
                name: name.to_string(),
                defined,
                begin_space: space.to_string(),
                args: Vec::new(),
            },
        );
    }

    fn close_environment(&mut self, end: Option<(&'s str, &'s str)>, end_pos: usize) {
        if let Some((
            OpenKind::Environment {
                name,
                defined,
                begin_space,
                args,
            },
            body,
            span,
        )) = self.close(end_pos)
        {
            self.nodes.push(Node::Environment {
                name,
                defined,
                begin_space,
                args,
                body,
                end_space: end.map(|(_, space)| space.to_string()),
                span,
            });
        }
    }

    fn diagnostic(
        &mut self,
        severity: Severity,
        code: &'static str,
        message: fmt::Arguments<'_>,
        span: Span,
    ) {
        self.diagnostics.push(
            Diagnostic::new(severity, message.to_string())
                .with_span(span)
                .with_code(code),
        );
    }
}

#[cfg(all(test, feature = "writer-builder"))]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> LatexDoc {
        let (doc, diags) = parse(src);
        let warnings: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .collect();
        assert!(warnings.is_empty(), "{src:?}: {warnings:?}");
        doc
    }

    fn has_code(src: &str, code: &str) -> bool {
        parse(src).1.iter().any(|d| d.code == code)
    }

    fn command<'a>(node: &'a Node, expected: &str) -> &'a [Arg] {
        match node {
            Node::Command { name, args, .. } if name == expected => args,
            other => panic!("expected command {expected}, got {other:?}"),
        }
    }

    fn kinds(args: &[Arg]) -> Vec<ArgKind> {
        args.iter().map(|arg| arg.kind).collect()
    }

    fn text_of(nodes: &[Node]) -> &str {
        match nodes {
            [Node::Text { value, .. }] => value,
            other => panic!("expected one text node, got {other:?}"),
        }
    }

    #[test]
    fn text_lines_are_one_node() {
        let doc = parse_ok("Hello\n world");
        assert_eq!(
            doc.nodes,
            [Node::Text {
                value: "Hello\n world".to_string(),
                span: Span::new(0, 12)
            }]
        );
    }

    #[test]
    fn undefined_command_has_no_arguments() {
        let (doc, _) = parse("\\section{Intro}");
        assert!(matches!(&doc.nodes[0], Node::ControlSymbol { name, .. } if name == "section"));
        assert!(matches!(&doc.nodes[1], Node::Group { closed: true, .. }));
        assert!(has_code("\\section{Intro}", "latex::unresolved-command"));
    }

    #[test]
    fn newcommand_arity_applies_to_uses() {
        let doc = parse_ok("\\newcommand*{\\g}[2][Hi]{#1, #2!}\\g[Yo]{A}\\g{B}\\g C D");
        assert_eq!(
            kinds(command(&doc.nodes[0], "newcommand")),
            [
                ArgKind::Star,
                ArgKind::Brace,
                ArgKind::Bracket,
                ArgKind::Bracket,
                ArgKind::Brace
            ]
        );
        assert_eq!(
            kinds(command(&doc.nodes[1], "g")),
            [ArgKind::Bracket, ArgKind::Brace]
        );
        assert_eq!(kinds(command(&doc.nodes[2], "g")), [ArgKind::Brace]);
        let args = command(&doc.nodes[3], "g");
        assert_eq!(kinds(args), [ArgKind::Token]);
        assert_eq!(text_of(&args[0].nodes), "C");
        assert_eq!(args[0].before.len(), 1);
        assert_eq!(text_of(&doc.nodes[4..]), " D");
    }

    #[test]
    fn space_after_a_command_without_the_optional_argument_stays_outside() {
        let doc = parse_ok("\\newcommand\\g[1][x]{#1}\\g  a");
        assert!(command(&doc.nodes[1], "g").is_empty());
        assert!(matches!(&doc.nodes[2], Node::IgnoredSpace { value, .. } if value == "  "));
    }

    #[test]
    fn bracket_argument_ends_at_first_unbraced_bracket() {
        let doc = parse_ok("\\newcommand\\g[1][x]{#1}\\g[a[b{]}c]d]");
        let args = command(&doc.nodes[1], "g");
        assert_eq!(args[0].nodes.len(), 3);
        assert_eq!(text_of(&doc.nodes[2..]), "d]");
    }

    #[test]
    fn def_parameters() {
        let doc = parse_ok("\\def\\add#1#2{#1+#2}\\add{a} b");
        assert_eq!(
            kinds(command(&doc.nodes[0], "def")),
            [ArgKind::Token, ArgKind::Parameters, ArgKind::Brace]
        );
        assert_eq!(
            kinds(command(&doc.nodes[1], "add")),
            [ArgKind::Brace, ArgKind::Token]
        );
    }

    #[test]
    fn only_a_single_control_sequence_can_be_defined() {
        for definition in [
            "\\newcommand{\\my@x}[2]{q}",
            "\\newcommand{\\my\\x}[2]{q}",
            "\\newcommand{\\my{}}[2]{q}",
            "\\newcommand\\my@x[2]{\\def\\my#1#2{q}}",
            "\\def\\my@x#1{q}",
            "\\newcommand\\my@x\\relax",
            "\\newcommand\\my@x [2][d]q",
        ] {
            let src = format!("\\newcommand{{\\my}}{{X}}{definition}\\my text");
            let (doc, _) = parse(&src);
            assert_eq!(text_of(&doc.nodes[doc.nodes.len() - 1..]), "text", "{src}");
            assert!(has_code(&src, "latex::invalid-name"), "{src}");
            assert_eq!(crate::emit::emit(&doc), src);
        }
        for definition in [
            "\\renewcommand\\@x[1]{#1.}",
            "\\newcommand\\@x{q}",
            "\\newcommand\\@@x@y\\relax",
            "\\def\\@x#1{q}",
        ] {
            let src = format!("{definition}\\@ text");
            let (doc, _) = parse(&src);
            assert!(
                matches!(&doc.nodes[..], [Node::Command { .. },
                    Node::ControlSymbol { name, .. }, Node::Text { .. }] if name == "@"),
                "{src}: {:?}",
                doc.nodes
            );
            assert!(has_code(&src, "latex::invalid-name"), "{src}");
            assert_eq!(crate::emit::emit(&doc), src);
        }
        let doc = parse_ok("\\newcommand\\@[1]{q}\\@{a}");
        assert_eq!(kinds(command(&doc.nodes[1], "@")), [ArgKind::Brace]);
        for definition in ["\\newcommand{}{q}", "\\newenvironment{a\\b}{}{}"] {
            assert!(has_code(definition, "latex::invalid-name"), "{definition}");
        }
        parse_ok("\\newcommand{ \\x %c\n }{q}\\newcommand\\,{@}");
    }

    #[test]
    fn math_does_not_protect_a_bracket() {
        let src = "\\newcommand{\\g}[1][x]{(#1)}\\g[$a\\]{]}]b$]c";
        let (doc, _) = parse(src);
        let args = command(&doc.nodes[1], "g");
        assert_eq!(text_of(&args[0].nodes), "$a\\]{]}");
        assert!(args[0].closed);
        assert!(has_code(src, "latex::unterminated-math"));
        assert_eq!(crate::emit::emit(&doc), src);
    }

    #[test]
    fn verbatim_lines_are_one_node() {
        let doc = parse_ok("\\begin{verbatim}\na\n\nb\n\\end{verbatim}");
        assert!(matches!(&doc.nodes[0], Node::Environment { body, .. }
            if matches!(&body[..], [Node::Verbatim { value, span }]
                if value == "\na\n\nb\n" && *span == Span::new(16, 22))));
        assert!(!has_code(
            "\\begin{verbatim}\\end{verbatim}",
            "latex::unresolved-environment"
        ));
    }

    #[test]
    fn delimited_parameters_take_nothing() {
        let src = "\\def\\a#1.{#1}\\a x.";
        let doc = parse_ok(src);
        assert!(command(&doc.nodes[1], "a").is_empty());
        assert!(has_code(src, "latex::delimited-parameters"));
    }

    #[test]
    fn local_definitions_end_with_their_group() {
        for (open, close) in [("{", "}"), ("\\begingroup ", "\\endgroup ")] {
            let src = format!("\\def\\x{{o}}{open}\\def\\x#1{{i}}\\x{{a}}{close}\\x");
            let doc = parse_ok(&src);
            assert!(command(doc.nodes.last().unwrap(), "x").is_empty());
        }
        let (doc, _) = parse("{\\def\\x{a}}\\x");
        assert!(matches!(&doc.nodes[1], Node::ControlSymbol { .. }));
    }

    #[test]
    fn global_definitions_escape() {
        for src in [
            "{\\gdef\\x{a}}\\x",
            "{\\global\\long\\def\\x{a}}\\x",
            "{\\def\\x#1{b}\\gdef\\x{a}}\\x",
        ] {
            let doc = parse_ok(src);
            assert!(command(doc.nodes.last().unwrap(), "x").is_empty());
        }
    }

    #[test]
    fn providecommand_keeps_an_existing_definition() {
        let doc = parse_ok("\\def\\x{a}\\providecommand\\x[1]{b}\\x{c}");
        assert!(command(&doc.nodes[2], "x").is_empty());
    }

    #[test]
    fn definition_bodies_need_not_balance() {
        let doc =
            parse_ok("\\newenvironment{e}{\\begin{center}$}{$\\end{center}}\\begin{e}x\\end{e}");
        assert!(matches!(&doc.nodes[1],
            Node::Environment { name, defined: true, body, .. }
                if name == "e" && text_of(body) == "x"));
    }

    #[test]
    fn environment_arguments() {
        let doc = parse_ok("\\newenvironment{e}[2][d]{#1#2}{}\\begin{e}[p] {q}x\\end{e}");
        match &doc.nodes[1] {
            Node::Environment { args, body, .. } => {
                assert_eq!(kinds(args), [ArgKind::Bracket, ArgKind::Brace]);
                assert_eq!(text_of(body), "x");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn undefined_environment_has_a_parsed_body() {
        let src = "\\begin{document}\\def\\x{a}\\x\\end{document}";
        let doc = parse_ok(src);
        match &doc.nodes[0] {
            Node::Environment { defined, body, .. } => {
                assert!(!defined);
                command(&body[1], "x");
            }
            other => panic!("{other:?}"),
        }
        assert!(has_code(src, "latex::unresolved-environment"));
    }

    #[test]
    fn verbatim_and_verb_are_not_tokenized() {
        let doc = parse_ok("\\begin{verbatim}\\a{%\\end{x}\\end{verbatim}\\verb*|{%|");
        match &doc.nodes[0] {
            Node::Environment { body, .. } => {
                assert!(matches!(&body[..],
                    [Node::Verbatim { value, .. }] if value == "\\a{%\\end{x}"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(&doc.nodes[1],
            Node::Verb { star: true, delim: '|', content, .. } if content == "{%"));
    }

    #[test]
    fn malformed_input_keeps_its_text() {
        for (src, code) in [
            ("{a", "latex::unterminated-group"),
            ("a}b", "latex::unmatched-close"),
            ("$a", "latex::unterminated-math"),
            ("\\verb|a", "latex::unterminated-verb"),
            ("\\begin{a}b", "latex::unterminated-environment"),
            ("\\end{a}", "latex::mismatched-end"),
            ("\\begin", "latex::malformed-begin"),
            ("\\def\\x#1{}\\x", "latex::missing-argument"),
            ("\\newcommand\\x[1]{\\y", "latex::unterminated-argument"),
            ("a#1", "latex::stray-parameter"),
        ] {
            assert!(has_code(src, code), "{src:?}: {:?}", parse(src).1);
            assert_eq!(crate::emit::emit(&parse(src).0), src);
        }
    }

    #[test]
    fn end_closes_what_was_left_open_inside() {
        let (doc, _) = parse("\\begin{a}{b\\end{a}c");
        match &doc.nodes[..] {
            [
                Node::Environment {
                    body, end_space, ..
                },
                Node::Text { .. },
            ] => {
                assert!(end_space.is_some());
                assert!(matches!(&body[..], [Node::Group { closed: false, .. }]));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nesting_is_limited_like_tex() {
        let src = format!("{}a{}b", "{".repeat(100_000), "}".repeat(100_000));
        let (doc, diags) = parse(&src);
        assert_eq!(doc.nodes.len(), 2);
        assert!(diags.iter().any(|d| d.code == "latex::nesting-limit"));
        assert_eq!(crate::emit::emit(&doc), src);
    }

    #[test]
    fn strip_spans_reaches_arguments() {
        let mut doc = parse_ok("\\def\\x#1{a}\\x{ $y$}");
        doc.strip_spans();
        let args = command(&doc.nodes[1], "x");
        assert_eq!(args[0].span, Span::NONE);
        assert_eq!(args[0].nodes[1].span(), Span::NONE);
    }
}
