//! `emit()`: writes a tree through [`Writer`].

use crate::ast::{Arg, LatexDoc, Node};
use crate::events::Event;
use crate::writer::Writer;
use std::io::Write;

pub fn emit(doc: &LatexDoc) -> String {
    emit_nodes(&doc.nodes)
}

/// The LaTeX source of a single node.
pub fn emit_one(node: &Node) -> String {
    emit_nodes(std::slice::from_ref(node))
}

fn emit_nodes(nodes: &[Node]) -> String {
    let mut writer = Writer::new(Vec::new());
    write_nodes(nodes, &mut writer);
    // The writer only ever writes whole `str`s.
    String::from_utf8(writer.finish()).unwrap_or_default()
}

fn write_nodes<W: Write>(nodes: &[Node], w: &mut Writer<W>) {
    for node in nodes {
        write_node(node, w);
    }
}

fn close_or(closed: bool, event: Event<'static>) -> Event<'static> {
    if closed { event } else { Event::Unclosed }
}

fn write_node<W: Write>(node: &Node, w: &mut Writer<W>) {
    match node {
        Node::Text { value, .. } => w.write_event(Event::Text(value.into())),
        Node::Comment { value, .. } => w.write_event(Event::Comment(value.into())),
        Node::IgnoredSpace { value, .. } => w.write_event(Event::IgnoredSpace(value.into())),
        Node::ParBreak { value, .. } => w.write_event(Event::ParBreak(value.into())),
        Node::Group { body, closed, .. } => {
            w.write_event(Event::GroupOpen);
            write_nodes(body, w);
            w.write_event(close_or(*closed, Event::GroupClose));
        }
        Node::ControlSymbol { name, .. } => w.write_event(Event::ControlSequence(name.into())),
        Node::Command { name, args, .. } => {
            w.write_event(Event::CommandStart(name.into()));
            write_args(args, w);
            w.write_event(Event::CommandEnd);
        }
        Node::Environment {
            name,
            defined,
            begin_space,
            args,
            body,
            end_space,
            ..
        } => {
            w.write_event(Event::EnvironmentBegin {
                name: name.into(),
                space: begin_space.into(),
                defined: *defined,
            });
            write_args(args, w);
            write_nodes(body, w);
            w.write_event(match end_space {
                Some(space) => Event::EnvironmentEnd {
                    name: name.into(),
                    space: space.into(),
                },
                None => Event::Unclosed,
            });
        }
        Node::Verbatim { value, .. } => w.write_event(Event::VerbatimEnvBody(value.into())),
        Node::MathInline { source, .. } => w.write_event(Event::MathInline(source.into())),
        Node::MathDisplay { source, .. } => w.write_event(Event::MathDisplay(source.into())),
        Node::AlignTab { .. } => w.write_event(Event::AlignTab),
        Node::Tie { .. } => w.write_event(Event::Tie),
        Node::Verb {
            space,
            star,
            delim,
            content,
            ..
        } => w.write_event(Event::Verb {
            space: space.into(),
            star: *star,
            delim: *delim,
            content: content.into(),
        }),
    }
}

fn write_args<W: Write>(args: &[Arg], w: &mut Writer<W>) {
    for arg in args {
        write_nodes(&arg.before, w);
        w.write_event(Event::ArgumentStart(arg.kind));
        write_nodes(&arg.nodes, w);
        w.write_event(close_or(arg.closed, Event::ArgumentEnd(arg.kind)));
    }
}

/// The source of an environment's `\begin{name}` and arguments.
#[cfg(feature = "rescribe")]
pub(crate) fn emit_environment_begin(name: &str, space: &str, args: &[Arg]) -> String {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::EnvironmentBegin {
        name: name.into(),
        space: space.into(),
        defined: true,
    });
    write_args(args, &mut writer);
    String::from_utf8(writer.finish()).unwrap_or_default()
}

/// The source of an environment's `\end{name}`.
#[cfg(feature = "rescribe")]
pub(crate) fn emit_environment_end(name: &str, space: &str) -> String {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::EnvironmentEnd {
        name: name.into(),
        space: space.into(),
    });
    String::from_utf8(writer.finish()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Span;
    use crate::parse::parse;

    #[test]
    fn reproduces_the_source() {
        for src in [
            "Hello world",
            "  indented\n\n  \n paragraphs \n",
            "\\section  {Intro}\\foo\nbar",
            "\\newcommand *{\\norm}[1]{\\lVert #1 \\rVert}\\norm{x}\\norm y",
            "\\newcommand\\R%c\n {\\mathbb{R}}",
            "\\newenvironment{e}[1]{[}{]}\\begin{e}{a}x\\end {e}",
            "\\begin{tabular}{ll}a & b\\\\[2pt] c & d\\end{tabular}",
            "$x^2$ and $$y=1$$ and \\(z\\) and \\[w\\]",
            "\\verb |a{b}| \\begin{verbatim}a\\b{c}\\end{verbatim}",
            "{\\begin{a}}$x \\end{b}\\",
            "%only a comment",
            "\\begin {a",
            "a~b \\newcommand\\a@b[1]{#1}\\def\\c@d#1{}",
        ] {
            assert_eq!(emit(&parse(src).0), src);
        }
    }

    #[test]
    fn normalized_handmade_document_roundtrips() {
        let text = |value: &str| Node::Text {
            value: value.to_string(),
            span: Span::NONE,
        };
        let mut doc = LatexDoc {
            nodes: vec![
                Node::ControlSymbol {
                    name: "foo".to_string(),
                    span: Span::NONE,
                },
                text("a"),
                text("b"),
            ],
        };
        let (mut parsed, _) = parse(&emit(&doc));
        doc.normalize();
        assert_eq!(doc, *parsed.strip_spans());
    }
}
