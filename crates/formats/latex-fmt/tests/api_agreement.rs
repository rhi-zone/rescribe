//! Checks over all LaTeX fixtures that the reader and writer APIs agree.

#![cfg(all(feature = "read", feature = "write"))]

use latex_fmt::batch::StreamingParser;
use latex_fmt::events::{Event, OwnedEvent};
use latex_fmt::writer::Writer;
use latex_fmt::{Arg, LatexDoc, Node};
use rescribe_format_api::{Emit, Events, Parse};
use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/latex");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let input = std::fs::read(path.join("input.tex")).ok()?;
            Some((path.display().to_string(), input))
        })
        .collect();
    assert!(!inputs.is_empty());
    inputs
}

fn owned_events(input: &[u8]) -> Vec<OwnedEvent> {
    LatexDoc::events(input).map(Event::into_owned).collect()
}

/// Joins neighboring text and verbatim events, which are one node each.
fn joined(events: Vec<OwnedEvent>) -> Vec<OwnedEvent> {
    let mut out: Vec<OwnedEvent> = Vec::new();
    for event in events {
        match (out.last_mut(), &event) {
            (Some(Event::Text(last)), Event::Text(s))
            | (Some(Event::VerbatimEnvBody(last)), Event::VerbatimEnvBody(s)) => {
                last.to_mut().push_str(s);
            }
            _ => out.push(event),
        }
    }
    out
}

fn tree_events(nodes: &[Node], out: &mut Vec<OwnedEvent>) {
    let own = |s: &String| s.clone().into();
    let close = |closed: bool, event| if closed { event } else { Event::Unclosed };
    for node in nodes {
        match node {
            Node::Text { value, .. } => out.push(Event::Text(own(value))),
            Node::Comment { value, .. } => out.push(Event::Comment(own(value))),
            Node::IgnoredSpace { value, .. } => out.push(Event::IgnoredSpace(own(value))),
            Node::ParBreak { value, .. } => out.push(Event::ParBreak(own(value))),
            Node::Group { body, closed, .. } => {
                out.push(Event::GroupOpen);
                tree_events(body, out);
                out.push(close(*closed, Event::GroupClose));
            }
            Node::ControlSymbol { name, .. } => out.push(Event::ControlSequence(own(name))),
            Node::Command { name, args, .. } => {
                out.push(Event::CommandStart(own(name)));
                argument_events(args, out);
                out.push(Event::CommandEnd);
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
                out.push(Event::EnvironmentBegin {
                    name: own(name),
                    space: own(begin_space),
                    defined: *defined,
                });
                argument_events(args, out);
                tree_events(body, out);
                out.push(match end_space {
                    Some(space) => Event::EnvironmentEnd {
                        name: own(name),
                        space: own(space),
                    },
                    None => Event::Unclosed,
                });
            }
            Node::Verbatim { value, .. } => out.push(Event::VerbatimEnvBody(own(value))),
            Node::MathInline { source, .. } => out.push(Event::MathInline(own(source))),
            Node::MathDisplay { source, .. } => out.push(Event::MathDisplay(own(source))),
            Node::AlignTab { .. } => out.push(Event::AlignTab),
            Node::Tie { .. } => out.push(Event::Tie),
            Node::Verb {
                space,
                star,
                delim,
                content,
                ..
            } => out.push(Event::Verb {
                space: own(space),
                star: *star,
                delim: *delim,
                content: own(content),
            }),
        }
    }
}

fn argument_events(args: &[Arg], out: &mut Vec<OwnedEvent>) {
    for arg in args {
        tree_events(&arg.before, out);
        out.push(Event::ArgumentStart(arg.kind));
        tree_events(&arg.nodes, out);
        out.push(if arg.closed {
            Event::ArgumentEnd(arg.kind)
        } else {
            Event::Unclosed
        });
    }
}

#[test]
fn events_match_the_tree() {
    for (name, input) in fixtures() {
        let mut expected = vec![Event::StartDocument];
        tree_events(&LatexDoc::parse(&input).0.nodes, &mut expected);
        expected.push(Event::EndDocument);
        assert_eq!(joined(owned_events(&input)), joined(expected), "{name}");
    }
}

#[test]
fn chunked_input_gives_the_same_events() {
    for (name, input) in fixtures() {
        let expected = owned_events(&input);
        for chunk_len in [1, 7, 64] {
            let events = RefCell::new(Vec::new());
            let mut parser = StreamingParser::new(|event| events.borrow_mut().push(event));
            for chunk in input.chunks(chunk_len) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(
                events.into_inner(),
                expected,
                "{name}, chunks of {chunk_len}"
            );
        }
    }
}

#[test]
fn writer_and_emit_reproduce_the_input() {
    for (name, input) in fixtures() {
        let mut writer = Writer::new(Vec::new());
        for event in LatexDoc::events(&input) {
            writer.write_event(event);
        }
        assert_eq!(writer.finish(), input, "{name}");
        assert_eq!(LatexDoc::parse(&input).0.emit(), input, "{name}");
    }
}

#[test]
fn writer_writes_each_event_at_once() {
    struct Counter<'a>(&'a Cell<usize>);

    impl io::Write for Counter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.set(self.0.get() + bytes.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let written = Cell::new(0);
    let mut writer = Writer::new(Counter(&written));
    for i in 1..=10 {
        writer.write_event(Event::Text("text".into()));
        assert_eq!(written.get(), 4 * i);
    }
}
