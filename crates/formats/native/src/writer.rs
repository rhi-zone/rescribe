//! Event-driven writer.

use crate::events::Event;
use crate::lex::is_name_char;
use std::io::{self, Write};

/// Deeper nodes are indented no further, which keeps the output's size
/// proportional to the document's.
const MAX_INDENT: usize = 40;

/// An open construct and what has been written of it.
enum Frame {
    Metadata { count: usize },
    Resources { count: usize },
    Resource { count: usize },
    Node { props: usize, has_children: bool },
    List { count: usize },
    Map { count: usize },
}

/// Writes each event to the sink as it arrives.
///
/// After an I/O error nothing more is written; [`Writer::try_finish`] reports
/// the error, [`Writer::finish`] ignores it.
pub struct Writer<W: Write> {
    sink: W,
    stack: Vec<Frame>,
    error: Option<io::Error>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            stack: Vec::new(),
            error: None,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument { bom } => {
                if bom {
                    self.put("\u{feff}");
                }
                self.put("Document {\n");
            }
            Event::EndDocument => self.put("}\n"),
            Event::StartMetadata => {
                self.put("  metadata: {");
                self.stack.push(Frame::Metadata { count: 0 });
            }
            Event::StartResources => {
                self.put("  resources: [");
                self.stack.push(Frame::Resources { count: 0 });
            }
            Event::StartResource => {
                if let Some(Frame::Resources { count }) = self.stack.last_mut() {
                    *count += 1;
                    if *count == 1 {
                        self.put("\n");
                    }
                }
                self.put("    Resource {");
                self.stack.push(Frame::Resource { count: 0 });
            }
            Event::StartNode { kind } => self.start_node(&kind),
            Event::Key(key) => self.key(&key),
            Event::String(value) => self.scalar(format_args!("{value:?}")),
            Event::Int(value) => self.scalar(format_args!("{value}")),
            // `{}` would write 1.0 as the integer `1`.
            Event::Float(value) => self.scalar(format_args!("{value:?}")),
            Event::Bool(value) => self.scalar(format_args!("{value}")),
            Event::StartList => {
                self.before_value();
                self.put("[");
                self.stack.push(Frame::List { count: 0 });
            }
            Event::StartMap => {
                self.before_value();
                self.put("{");
                self.stack.push(Frame::Map { count: 0 });
            }
            Event::EndMetadata
            | Event::EndResources
            | Event::EndResource
            | Event::EndNode
            | Event::EndList
            | Event::EndMap => self.end(),
        }
    }

    /// Return the sink, ignoring any I/O error.
    pub fn finish(self) -> W {
        self.sink
    }

    /// Return the sink, or the first I/O error.
    pub fn try_finish(self) -> io::Result<W> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.sink),
        }
    }

    fn start_node(&mut self, kind: &str) {
        match self.stack.last_mut() {
            Some(Frame::Node {
                props,
                has_children,
            }) => {
                let close_props = *props > 0 && !*has_children;
                if !std::mem::replace(has_children, true) {
                    self.put(if close_props { " }) [\n" } else { ") [\n" });
                }
            }
            _ => self.put("  content:\n"),
        }
        self.indent();
        self.name(kind);
        self.put("(");
        self.stack.push(Frame::Node {
            props: 0,
            has_children: false,
        });
    }

    fn key(&mut self, key: &str) {
        let separator = match self.stack.last_mut() {
            Some(Frame::Metadata { count }) => {
                *count += 1;
                if *count == 1 { "\n    " } else { "    " }
            }
            Some(Frame::Resource { count }) => {
                *count += 1;
                if *count == 1 { " " } else { ", " }
            }
            Some(Frame::Node { props, .. }) => {
                *props += 1;
                if *props == 1 { " { " } else { ", " }
            }
            Some(Frame::Map { count }) => {
                *count += 1;
                if *count == 1 { "" } else { ", " }
            }
            _ => "",
        };
        self.put(separator);
        self.name(key);
        self.put(": ");
    }

    fn scalar(&mut self, value: std::fmt::Arguments<'_>) {
        self.before_value();
        self.put_fmt(value);
        self.after_value();
    }

    fn before_value(&mut self) {
        if let Some(Frame::List { count }) = self.stack.last_mut() {
            *count += 1;
            if *count > 1 {
                self.put(", ");
            }
        }
    }

    fn after_value(&mut self) {
        if let Some(Frame::Metadata { .. }) = self.stack.last() {
            self.put("\n");
        }
    }

    fn end(&mut self) {
        match self.stack.pop() {
            Some(Frame::Metadata { count: 0 }) => self.put("}\n"),
            Some(Frame::Metadata { .. }) => self.put("  }\n"),
            Some(Frame::Resources { count: 0 }) => self.put("]\n"),
            Some(Frame::Resources { .. }) => self.put("  ]\n"),
            Some(Frame::Resource { .. }) => self.put(" }\n"),
            Some(Frame::Node {
                has_children: true, ..
            }) => {
                self.indent();
                self.put("]\n");
            }
            Some(Frame::Node { props: 0, .. }) => self.put(")\n"),
            Some(Frame::Node { .. }) => self.put(" })\n"),
            Some(Frame::List { .. }) => {
                self.put("]");
                self.after_value();
            }
            Some(Frame::Map { .. }) => {
                self.put("}");
                self.after_value();
            }
            None => {}
        }
    }

    /// Indent a line of a node whose open ancestors are on the stack.
    fn indent(&mut self) {
        for _ in 0..(self.stack.len() + 2).min(MAX_INDENT) {
            self.put("  ");
        }
    }

    fn name(&mut self, name: &str) {
        if !name.is_empty() && name.chars().all(is_name_char) {
            self.put(name);
        } else {
            self.put_fmt(format_args!("{name:?}"));
        }
    }

    fn put(&mut self, s: &str) {
        if self.error.is_none() {
            self.error = self.sink.write_all(s.as_bytes()).err();
        }
    }

    fn put_fmt(&mut self, args: std::fmt::Arguments<'_>) {
        if self.error.is_none() {
            self.error = self.sink.write_fmt(args).err();
        }
    }
}
