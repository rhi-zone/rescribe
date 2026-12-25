#![no_main]

//! Round trip from the crate's own tree: arbitrary tree, `emit()`, `parse()`,
//! equal trees.
//!
//! What a command takes depends on the definitions before it, so the
//! generator makes only trees that `parse()` can give: a `Command` or defined
//! `Environment` follows its definition, and a `ControlSymbol` has a name
//! that nothing defines.

use latex_fmt::{Arg, ArgKind, LatexDoc, Node, Span};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Parse as _};

struct Gen<'a> {
    data: std::slice::Iter<'a, u8>,
}

fn text(value: impl Into<String>) -> Node {
    Node::Text {
        value: value.into(),
        span: Span::NONE,
    }
}

fn control(name: impl Into<String>) -> Node {
    Node::ControlSymbol {
        name: name.into(),
        span: Span::NONE,
    }
}

fn command(name: impl Into<String>, args: Vec<Arg>) -> Node {
    Node::Command {
        name: name.into(),
        args,
        span: Span::NONE,
    }
}

fn brace(nodes: Vec<Node>) -> Arg {
    Arg::new(ArgKind::Brace, nodes)
}

impl Gen<'_> {
    fn byte(&mut self) -> u8 {
        self.data.next().copied().unwrap_or(0)
    }

    fn word(&mut self, first: u8) -> String {
        let len = self.byte() % 6 + 1;
        (0..len)
            .map(|_| char::from(self.byte() % 26 + first))
            .collect()
    }

    /// A lowercase name that means nothing to the parser yet.
    fn definable_name(&mut self) -> String {
        let name = self.word(b'a');
        match name.as_str() {
            "def" | "edef" | "gdef" | "xdef" | "begin" | "end" | "verb" | "global" | "long"
            | "outer" => format!("my{name}"),
            _ => name,
        }
    }

    fn leaves(&mut self, max: u8, depth: u8, in_argument: bool) -> Vec<Node> {
        let count = self.byte() % (max + 1);
        (0..count).map(|_| self.leaf(depth, in_argument)).collect()
    }

    fn leaf(&mut self, depth: u8, in_argument: bool) -> Node {
        let span = Span::NONE;
        match self.byte() % 8 {
            // Uppercase, so that it is never a defined name.
            1 => control(self.word(b'A')),
            2 => Node::MathInline {
                source: self.word(b'a'),
                span,
            },
            3 => Node::MathDisplay {
                source: self.word(b'a'),
                span,
            },
            4 => Node::AlignTab { span },
            5 => Node::Tie { span },
            // TeX has tokenized an argument before `\verb` can act.
            6 if !in_argument => Node::Verb {
                space: String::new(),
                star: self.byte() % 2 == 1,
                delim: '|',
                content: self.word(b'a'),
                span,
            },
            7 if depth < 3 => Node::Group {
                body: self.leaves(2, depth + 1, in_argument),
                closed: true,
                span,
            },
            _ => text(self.word(b'a')),
        }
    }

    fn defined_command(&mut self, out: &mut Vec<Node>) {
        let name = self.definable_name();
        let count = self.byte() % 3;
        out.push(command(
            "newcommand",
            vec![
                brace(vec![control(name.clone())]),
                Arg::new(ArgKind::Bracket, vec![text(count.to_string())]),
                brace(self.leaves(2, 1, true)),
            ],
        ));
        let args = (0..count).map(|_| brace(self.leaves(2, 1, true))).collect();
        out.push(command(name, args));
    }

    fn defined_environment(&mut self, out: &mut Vec<Node>) {
        let name = self.definable_name();
        out.push(command(
            "newenvironment",
            vec![
                brace(vec![text(name.clone())]),
                brace(self.leaves(1, 1, true)),
                brace(self.leaves(1, 1, true)),
            ],
        ));
        out.push(Node::Environment {
            name,
            defined: true,
            begin_space: String::new(),
            args: Vec::new(),
            body: self.leaves(2, 1, false),
            end_space: Some(String::new()),
            span: Span::NONE,
        });
    }

    fn document(&mut self) -> LatexDoc {
        let mut nodes = Vec::new();
        for _ in 0..self.byte() % 6 + 1 {
            match self.byte() % 5 {
                0 => self.defined_command(&mut nodes),
                1 => self.defined_environment(&mut nodes),
                2 => {
                    nodes.push(Node::Comment {
                        value: self.word(b'a'),
                        span: Span::NONE,
                    });
                    nodes.push(Node::IgnoredSpace {
                        value: "\n".to_string(),
                        span: Span::NONE,
                    });
                }
                _ => nodes.push(self.leaf(0, false)),
            }
        }
        LatexDoc { nodes }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut doc = Gen { data: data.iter() }.document();
    let emitted = doc.emit();
    let (mut parsed, diagnostics) = LatexDoc::parse(&emitted);
    doc.normalize();
    parsed.strip_spans();
    assert_eq!(
        doc,
        parsed,
        "emitted: {:?}\ndiagnostics: {diagnostics:?}",
        String::from_utf8_lossy(&emitted)
    );
});
