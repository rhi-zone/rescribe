//! Streaming Texinfo writer.
//!
//! Every construct's opening syntax is known from its `Start*` event, so events are written as
//! they come. Only the space between two blocks is held back, because a paragraph is followed by
//! an empty line, or by just a line break or `@tab`, depending on what comes next.

use std::io::Write;

use crate::ast::*;
use crate::events::Event;

/// Writes Texinfo source from events.
///
/// ```
/// use texinfo::{HeadingKind, OwnedEvent, Writer};
///
/// let mut writer = Writer::new(Vec::new());
/// writer.write_event(OwnedEvent::StartHeading { level: 1, kind: HeadingKind::Numbered });
/// writer.write_event(OwnedEvent::Text("Hello".into()));
/// writer.write_event(OwnedEvent::EndHeading);
/// assert_eq!(writer.finish(), b"@chapter Hello\n");
/// ```
///
/// Errors from the sink are ignored.
pub struct Writer<W: Write> {
    sink: W,
    /// Output not yet passed to the sink.
    out: String,
    stack: Vec<Open>,
    /// One entry per open construct that holds text, innermost last.
    text: Vec<TextContext>,
    gap: Gap,
    at_line_start: bool,
    /// A command that extends to the end of its line has been written.
    needs_line_break: bool,
    /// The last thing written is an `@` that ends its line.
    after_newline_symbol: bool,
}

/// Output is passed on when it reaches this size, or when a top-level block ends.
const FLUSH_SIZE: usize = 4096;

/// What an open construct needs when it ends, or for what is inside it.
enum Open {
    Environment {
        command: Environment,
        preformatted: bool,
    },
    Argument {
        definition: bool,
    },
    List {
        ordered: bool,
    },
    /// Its first block, if a paragraph, goes on the line of the `@item`.
    ListItem {
        empty: bool,
    },
    DefinitionList(TableCommand),
    DefinitionItem,
    DefinitionTerm,
    Table,
    TableRow {
        cells: usize,
    },
    TableCell {
        empty: bool,
    },
    Heading,
    Paragraph,
    Preformatted,
    MenuEntry,
    RawBlock(RawCommand),
    TextLine {
        definition: bool,
        inline: bool,
    },
    Styled,
    /// Its first block, if a paragraph, comes right after the brace.
    Note {
        empty: bool,
    },
    /// How many more commas would separate arguments.
    Command {
        commas: usize,
    },
    /// `}` or nothing.
    Brace {
        braced: bool,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum TextContext {
    /// Blocks, inside a note.
    Blocks,
    /// Line breaks are spaces; an empty line would end the text.
    Paragraph,
    Preformatted,
    /// The text ends with its line, except that `@` at the end continues a definition line.
    Line {
        definition: bool,
    },
}

/// Space still to be written after the last block.
#[derive(Clone, Copy, PartialEq)]
enum Gap {
    None,
    /// After a paragraph, whose line is still open.
    Paragraph,
    /// After a block that reads better with an empty line after it.
    Block,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            stack: Vec::new(),
            text: Vec::new(),
            gap: Gap::None,
            at_line_start: true,
            needs_line_break: false,
            after_newline_symbol: false,
        }
    }

    /// Write what is held back and return the sink.
    pub fn finish(mut self) -> W {
        self.end_line();
        self.flush();
        self.sink
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        let ends_block = event.ends_block();
        self.process(event);
        if self.out.len() >= FLUSH_SIZE || (ends_block && self.stack.is_empty()) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let _ = self.sink.write_all(self.out.as_bytes());
        self.out.clear();
    }

    // ── Output primitives ────────────────────────────────────────────────────

    fn put(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if self.needs_line_break {
            self.break_line();
        }
        self.after_newline_symbol = false;
        self.out.push_str(s);
        self.at_line_start = s.ends_with('\n');
    }

    /// End the current line, if it has anything on it.
    fn break_line(&mut self) {
        if !self.at_line_start {
            self.out.push('\n');
            self.at_line_start = true;
        }
        self.needs_line_break = false;
    }

    fn end_line(&mut self) {
        self.gap = Gap::None;
        self.break_line();
    }

    fn put_closing_brace(&mut self) {
        // Where the line has to end first and the text ends with it, so do the braces.
        let ended = match self.text.last() {
            Some(TextContext::Line { definition }) => {
                self.needs_line_break || (self.after_newline_symbol && !definition)
            }
            _ => false,
        };
        if !ended {
            self.put("}");
        }
    }

    /// Get to where a block can start.
    fn start_block(&mut self) {
        let gap = self.gap;
        self.end_line();
        if gap != Gap::None {
            self.put("\n");
        }
        self.take_empty();
    }

    /// Whether the innermost open construct is an item, cell or note that has nothing in it yet,
    /// which it then no longer is.
    fn take_empty(&mut self) -> bool {
        match self.stack.last_mut() {
            Some(Open::ListItem { empty } | Open::TableCell { empty } | Open::Note { empty }) => {
                std::mem::take(empty)
            }
            _ => false,
        }
    }

    /// Whether what comes next is part of a text, rather than a block.
    fn in_text(&self) -> bool {
        !matches!(self.text.last(), None | Some(TextContext::Blocks))
    }

    /// Note that a block has ended with its line.
    fn end_block(&mut self) {
        self.end_line();
        if !self.in_preformatted() {
            self.gap = Gap::Block;
        }
    }

    fn in_preformatted(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(Open::Environment {
                preformatted: true,
                ..
            })
        )
    }

    /// End a line command's text.
    fn end_text_line(&mut self, definition: bool) {
        // A definition line would continue on the line after a final `@`.
        let continued = definition && self.after_newline_symbol;
        self.end_line();
        if continued {
            self.put("\n");
        }
    }

    fn put_command(&mut self, name: &str) {
        self.put("@");
        self.put(name);
    }

    /// Write a command and the source of its argument.
    fn put_command_line(&mut self, name: &str, argument: &str) {
        self.put_command(name);
        if !argument.is_empty() {
            self.put(" ");
            self.put(argument);
        }
    }

    fn put_end(&mut self, name: &str) {
        self.end_line();
        self.put("@end ");
        self.put(name);
        self.put("\n");
        self.end_block();
    }

    /// Write a directive without ending its line.
    fn put_directive(&mut self, name: &str, argument: &str) {
        match name {
            "" => self.put(argument),
            "\\input" => {
                self.put("\\input ");
                self.put(argument);
            }
            "\u{7f}" => {
                self.put(name);
                self.put(argument);
            }
            _ => self.put_command_line(name, argument),
        }
    }

    fn put_text(&mut self, text: &str) {
        let line_break = match self.text.last() {
            Some(TextContext::Preformatted) => "\n",
            _ => " ",
        };
        let escape_commas = matches!(self.stack.last(), Some(Open::Command { commas: 1.. }));
        let mut rest = text;
        while let Some(n) = rest.find(['@', '{', '}', ',', '\n']) {
            self.put(&rest[..n]);
            match rest.as_bytes()[n] {
                b'@' => self.put("@@"),
                b'{' => self.put("@{"),
                b'}' => self.put("@}"),
                b',' if escape_commas => self.put("@comma{}"),
                b',' => self.put(","),
                _ => self.put(line_break),
            }
            rest = &rest[n + 1..];
        }
        self.put(rest);
    }

    // ── Events ───────────────────────────────────────────────────────────────

    fn open(&mut self, open: Open) {
        self.stack.push(open);
    }

    fn open_text(&mut self, open: Open, context: TextContext) {
        self.stack.push(open);
        self.text.push(context);
    }

    fn process(&mut self, event: Event<'_>) {
        match event {
            Event::StartHeading { level, kind } => {
                self.start_block();
                self.put_command(kind.command(level));
                self.put(" ");
                self.open_text(Open::Heading, TextContext::Line { definition: false });
            }
            Event::StartParagraph => {
                if !self.take_empty() {
                    self.start_block();
                } else if !matches!(self.stack.last(), Some(Open::Note { .. })) {
                    self.put(" ");
                }
                self.open_text(Open::Paragraph, TextContext::Paragraph);
            }
            Event::StartPreformatted => {
                self.start_block();
                self.open_text(Open::Preformatted, TextContext::Preformatted);
            }
            Event::StartEnvironment { command } => {
                let preformatted = command.preformats_text(self.in_preformatted());
                self.start_block();
                self.put_command(command.name());
                self.open(Open::Environment {
                    command,
                    preformatted,
                });
            }
            Event::StartArgument => {
                self.put(" ");
                let definition = matches!(
                    self.stack.last(),
                    Some(Open::Environment { command, .. }) if command.is_definition()
                );
                self.open_text(
                    Open::Argument { definition },
                    TextContext::Line { definition },
                );
            }
            Event::StartList { ordered, marker } => {
                self.start_block();
                let name = if ordered { "enumerate" } else { "itemize" };
                self.put_command_line(name, marker.as_deref().unwrap_or(""));
                self.open(Open::List { ordered });
            }
            Event::StartListItem => {
                self.end_line();
                self.put_command("item");
                self.open(Open::ListItem { empty: true });
            }
            Event::StartDefinitionList { command, format } => {
                self.start_block();
                self.put_command_line(command.name(), &format);
                self.open(Open::DefinitionList(command));
            }
            Event::StartDefinitionItem => {
                self.end_line();
                self.open(Open::DefinitionItem);
            }
            Event::StartDefinitionTerm { itemx } => {
                self.end_line();
                self.put_command(if itemx { "itemx" } else { "item" });
                self.put(" ");
                self.open_text(
                    Open::DefinitionTerm,
                    TextContext::Line { definition: false },
                );
            }
            Event::StartTable { columns } => {
                self.start_block();
                self.put_command_line("multitable", &columns);
                self.open(Open::Table);
            }
            Event::StartTableRow { is_header } => {
                self.end_line();
                self.put_command(if is_header { "headitem" } else { "item" });
                self.open(Open::TableRow { cells: 0 });
            }
            Event::StartTableCell => {
                if let Some(Open::TableRow { cells }) = self.stack.last_mut() {
                    *cells += 1;
                    if *cells > 1 {
                        self.gap = Gap::None;
                        if !self.at_line_start && !self.needs_line_break {
                            self.put(" ");
                        }
                        self.put_command("tab");
                    }
                }
                self.open(Open::TableCell { empty: true });
            }
            Event::StartMenuEntry {
                name,
                node,
                separator,
            } => {
                self.start_block();
                self.put("* ");
                if let Some(name) = name {
                    self.put(&name);
                    self.put(": ");
                }
                self.put(&node);
                self.put(&separator);
                self.open_text(Open::MenuEntry, TextContext::Preformatted);
            }
            Event::StartRawBlock { command, argument } => {
                self.start_block();
                self.put_command_line(command.name(), &argument);
                self.put("\n");
                self.open(Open::RawBlock(command));
            }
            Event::RawText(text) => self.put(&text),
            Event::Conditional { command, argument } => {
                if self.in_text() {
                    self.break_line();
                } else {
                    self.start_block();
                }
                match argument {
                    Some(argument) => self.put_command_line(command.name(), &argument),
                    None => self.put_command_line("end", command.name()),
                }
                self.needs_line_break = true;
            }
            Event::Directive { name, argument } => {
                if !self.in_text() {
                    self.start_block();
                    self.put_directive(&name, &argument);
                    self.put("\n");
                } else {
                    self.put_directive(&name, &argument);
                    self.needs_line_break = true;
                }
            }
            Event::StartTextLine { command } => {
                let inline = self.in_text();
                if !inline {
                    self.start_block();
                } else {
                    self.break_line();
                }
                self.put_command(&command);
                self.put(" ");
                let definition = command.starts_with("def");
                self.open_text(
                    Open::TextLine { definition, inline },
                    TextContext::Line { definition },
                );
            }

            Event::Text(text) => self.put_text(&text),
            Event::SoftBreak => match self.text.last() {
                Some(TextContext::Line { .. }) => self.put(" "),
                _ if self.needs_line_break => self.break_line(),
                _ => self.put("\n"),
            },
            Event::LineBreak => self.put("@*"),
            Event::StartStyled { style } => {
                self.put_command(style.name());
                self.put("{");
                self.open(Open::Styled);
            }
            Event::StartNote { command } => {
                self.put_command(command.name());
                self.put("{");
                self.open_text(Open::Note { empty: true }, TextContext::Blocks);
            }
            Event::StartCommand { command } => {
                self.put_command(command.name());
                self.put("{");
                self.open(Open::Command {
                    commas: command.max_args() - 1,
                });
            }
            Event::NextArgument => {
                if let Some(Open::Command { commas }) = self.stack.last_mut() {
                    *commas = commas.saturating_sub(1);
                    self.put(", ");
                }
            }
            Event::StartAccent { accent, braced } => {
                self.put_command(accent.name());
                if braced {
                    self.put("{");
                } else if accent.is_word() {
                    self.put(" ");
                }
                self.open(Open::Brace { braced });
            }
            Event::StartGroup => {
                self.put("{");
                self.open(Open::Brace { braced: true });
            }
            Event::StartUnknown { name, braced } => {
                self.put_command(&name);
                if braced {
                    self.put("{");
                    self.open(Open::Brace { braced });
                }
            }
            Event::Symbol(kind) => {
                self.put_command(kind.name());
                if kind.takes_braces() {
                    self.put("{}");
                }
                self.after_newline_symbol = kind == SymbolKind::Newline;
            }
            Event::Verb { delimiter, content } => {
                let mut buffer = [0; 4];
                let delimiter = delimiter.encode_utf8(&mut buffer);
                self.put_command("verb{");
                self.put(delimiter);
                self.put(&content);
                self.put(delimiter);
                self.put("}");
            }
            Event::Raw { command, content } => {
                self.put_command(command.name());
                self.put("{");
                match self.text.last() {
                    Some(TextContext::Line { .. }) => self.put(&content.replace('\n', " ")),
                    _ => self.put(&content),
                }
                self.put("}");
            }

            Event::EndHeading
            | Event::EndParagraph
            | Event::EndPreformatted
            | Event::EndEnvironment
            | Event::EndArgument
            | Event::EndList
            | Event::EndListItem
            | Event::EndDefinitionList
            | Event::EndDefinitionItem
            | Event::EndDefinitionTerm
            | Event::EndTable
            | Event::EndTableRow
            | Event::EndTableCell
            | Event::EndMenuEntry
            | Event::EndRawBlock
            | Event::EndTextLine
            | Event::EndNote
            | Event::EndStyled
            | Event::EndCommand
            | Event::EndAccent
            | Event::EndGroup
            | Event::EndUnknown => self.close(),
        }
    }

    fn close(&mut self) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        match open {
            Open::Environment { command, .. } => self.put_end(command.name()),
            Open::List { ordered: true } => self.put_end("enumerate"),
            Open::List { ordered: false } => self.put_end("itemize"),
            Open::DefinitionList(command) => self.put_end(command.name()),
            Open::Table => self.put_end("multitable"),
            Open::RawBlock(command) => self.put_end(command.name()),
            Open::ListItem { .. }
            | Open::DefinitionItem
            | Open::TableRow { .. }
            | Open::TableCell { .. } => {}
            Open::Argument { definition } => {
                self.text.pop();
                self.end_text_line(definition);
            }
            Open::DefinitionTerm => {
                self.text.pop();
                self.end_line();
            }
            Open::Heading => {
                self.text.pop();
                self.end_block();
            }
            Open::Paragraph => {
                self.text.pop();
                self.gap = Gap::Paragraph;
            }
            Open::Preformatted | Open::MenuEntry => {
                self.text.pop();
                self.end_line();
            }
            Open::TextLine { definition, inline } => {
                self.text.pop();
                if inline {
                    self.needs_line_break = !self.at_line_start;
                } else {
                    self.end_text_line(definition);
                }
            }
            Open::Note { .. } => {
                self.text.pop();
                self.gap = Gap::None;
                self.put("}");
            }
            Open::Styled | Open::Command { .. } | Open::Brace { braced: true } => {
                self.put_closing_brace()
            }
            Open::Brace { braced: false } => {}
        }
    }
}
