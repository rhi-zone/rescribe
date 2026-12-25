//! Streaming Org-mode writer.
//!
//! Each event is written to the sink as it comes, except that inline objects
//! are kept until the paragraph, title, cell or the like that they are in ends:
//! whether text is markup in Org depends on what follows it.
//!
//! Blocks are separated by one blank line where Org allows it and by none where
//! Org requires that (a planning line, a property drawer, affiliated keywords).
//! Two adjacent lists, and anything after a footnote definition, need two, or,
//! inside a list item, less indentation.
//!
//! Text that looks like markup is escaped, so what is written reads back as the
//! same document. Where Org has no way to write something, the writer keeps as
//! much as it can and adds a [`Diagnostic`]; see
//! [`finish_with_diagnostics`](Writer::finish_with_diagnostics).
//!
//! ```
//! use org_fmt::{Event, Writer};
//!
//! let mut w = Writer::new(Vec::new());
//! w.write_event(Event::StartParagraph);
//! w.write_event(Event::Text("2 *3* 4".into()));
//! w.write_event(Event::EndParagraph);
//! assert_eq!(w.finish(), b"2 \\ast{}3* 4\n");
//! ```

use std::borrow::Cow;
use std::io::Write;

use crate::ast::{CheckboxState, Diagnostic, Severity};
use crate::block::{
    MAX_DEPTH, TodoKeywords, closed_by, closes, is_affiliated, is_heading, needs_comma, split_item,
    split_tags, split_title, starts_element, starts_margin_element, tag_separator,
};
use crate::events::Event;
use crate::run::{Context, Guard, Run};

/// What was written last in a container, for choosing the separator.
#[derive(Clone, Copy, PartialEq)]
enum Previous {
    Nothing,
    Heading,
    Planning,
    Keyword,
    /// A keyword that would attach itself to an element directly below.
    AffiliatedKeyword,
    List,
    FootnoteDef,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Heading,
    Planning,
    PropertyDrawer,
    Keyword,
    List,
    FootnoteDef,
    Paragraph,
    Other,
}

struct Container {
    previous: Previous,
    kind: ContainerKind,
    /// Column that the indentation of a list in it counts from.
    base: usize,
    /// Columns before each line.
    indent: usize,
    /// Column of the last list in it, where only indentation ends a list.
    /// Nothing after the list can be further in.
    list_column: Option<usize>,
    /// The line that closes it, as in [`closes`].
    closes: Option<String>,
    /// What would close the lines of text in it that look like the start of a
    /// block.
    text_openers: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum ContainerKind {
    Plain,
    List,
    /// Its first paragraph goes on the line that opened it.
    Item,
    FootnoteDef,
    Affiliated,
}

impl Container {
    fn new(kind: ContainerKind, indent: usize) -> Self {
        Container {
            previous: Previous::Nothing,
            kind,
            base: indent,
            indent,
            list_column: None,
            closes: None,
            text_openers: Vec::new(),
        }
    }
}

/// The heading being written, up to its title.
struct Heading {
    level: usize,
    todo: Option<String>,
    priority: Option<String>,
    commented: bool,
    tags: Vec<String>,
}

/// What the line of the item being opened has on it already.
#[derive(Clone, Copy)]
struct ItemLine {
    ordered: bool,
    /// Has a counter, checkbox or tag, so text cannot be read as one.
    marked: bool,
}

/// Streaming Org-mode writer. Errors from the sink are ignored; use a sink that
/// records them if they matter.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    containers: Vec<Container>,
    /// Inline objects not yet written.
    run: Run,
    heading: Option<Heading>,
    item: Option<ItemLine>,
    short_caption: Option<String>,
    /// Width of each column of the open table so far.
    widths: Vec<usize>,
    column: usize,
    /// At the start of a line, with the indentation not yet written.
    line_start: bool,
    /// Names of the open greater blocks.
    block_names: Vec<String>,
    /// Nesting as the parser will count it.
    depth: usize,
    todo_keywords: TodoKeywords,
    /// TODO keywords used but not defined yet.
    undefined_todo: Vec<String>,
    diagnostics: Vec<Diagnostic>,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            containers: vec![Container::new(ContainerKind::Plain, 0)],
            run: Run::default(),
            heading: None,
            item: None,
            short_caption: None,
            widths: Vec::new(),
            column: 0,
            line_start: true,
            block_names: Vec::new(),
            depth: 0,
            todo_keywords: TodoKeywords::default(),
            undefined_todo: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Write one event. Its bytes reach the sink before this returns, or, for an
    /// inline object, when the paragraph or the like around it ends.
    pub fn write_event(&mut self, event: Event<'_>) {
        self.process(event);
        if !self.out.is_empty() {
            let _ = self.sink.write_all(self.out.as_bytes());
            self.out.clear();
        }
    }

    /// End the last line and return the sink.
    pub fn finish(self) -> W {
        self.finish_with_diagnostics().0
    }

    /// [`finish`](Self::finish), and what could not be written as it was. The
    /// diagnostics have no spans, since the events have none.
    pub fn finish_with_diagnostics(mut self) -> (W, Vec<Diagnostic>) {
        self.end_line();
        let _ = self.sink.write_all(self.out.as_bytes());
        for word in std::mem::take(&mut self.undefined_todo) {
            if !self.todo_keywords.contains(&word) {
                self.report(
                    "org::undefined-todo",
                    format!("`{word}` reads back as text without a `#+TODO:` line that has it"),
                );
            }
        }
        (self.sink, self.diagnostics)
    }

    fn report(&mut self, code: &'static str, message: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::new(Severity::Warning, message).with_code(code));
    }

    fn not_representable(&mut self, message: &str) {
        self.report("org::not-representable", message);
    }

    fn top(&mut self) -> &mut Container {
        if self.containers.is_empty() {
            self.containers
                .push(Container::new(ContainerKind::Plain, 0));
        }
        let last = self.containers.len() - 1;
        &mut self.containers[last]
    }

    /// Write `s`, which has no line end in it.
    fn put(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if self.line_start {
            let indent = self.top().indent;
            self.out.extend(std::iter::repeat_n(' ', indent));
            self.line_start = false;
        }
        self.out.push_str(s);
    }

    fn newline(&mut self) {
        self.out.push('\n');
        self.line_start = true;
    }

    fn end_line(&mut self) {
        if !self.line_start {
            self.newline();
        }
    }

    fn put_line(&mut self, parts: &[&str]) {
        for part in parts {
            // A value with a line end in it cannot be written on one line.
            self.put(&part.replace(['\n', '\r'], " "));
        }
        self.end_line();
    }

    /// Separate the next block from the previous one.
    fn begin_block(&mut self, next: Next) {
        self.item = None;
        let top = self.top();
        let (previous, kind) = (top.previous, top.kind);
        let blank_lines = match (previous, next) {
            (Previous::Nothing, _) => 0,
            (Previous::Heading, Next::Planning | Next::PropertyDrawer) => 0,
            (Previous::Planning, Next::PropertyDrawer) => 0,
            (Previous::Keyword, Next::Keyword) => 0,
            (Previous::FootnoteDef, Next::FootnoteDef | Next::Heading) => 1,
            (Previous::FootnoteDef, _) => 2,
            (Previous::List, Next::List) if kind == ContainerKind::Plain => 2,
            (Previous::Other, Next::List) if kind == ContainerKind::Item => 0,
            _ => 1,
        };
        self.end_line();
        for _ in 0..blank_lines {
            self.newline();
        }
    }

    fn end_block(&mut self, previous: Previous) {
        self.end_line();
        self.top().previous = previous;
    }

    fn open(&mut self, container: Container) {
        if container.kind != ContainerKind::Affiliated {
            self.depth += 1;
        }
        self.containers.push(container);
    }

    /// Open a container that only the line `key` closes.
    fn open_delimited(&mut self, key: String) {
        let mut container = Container::new(ContainerKind::Plain, self.top().indent);
        container.closes = Some(key);
        self.open(container);
    }

    fn close(&mut self) -> Option<Container> {
        self.item = None;
        self.end_line();
        if self.containers.len() < 2 {
            return None;
        }
        let closed = self.containers.pop()?;
        if closed.kind != ContainerKind::Affiliated {
            self.depth -= 1;
        }
        if closed.closes.is_none() {
            let openers = closed.text_openers.clone();
            self.top().text_openers.extend(openers);
        }
        Some(closed)
    }

    /// Close a container with its closing line.
    fn close_delimited(&mut self, line: &[&str]) {
        if let Some(key) = self.close().and_then(|container| container.closes) {
            self.check_closing_line(&key);
        }
        self.put_line(line);
        self.end_block(Previous::Other);
    }

    /// Text further up that looks like the start of a block becomes one when a
    /// line that closes it is written.
    fn check_closing_line(&mut self, key: &str) {
        let opens = |container: &Container| container.text_openers.iter().any(|k| k == key);
        if self.containers.iter().any(opens) {
            self.not_representable("text above that looks like the start of a block becomes one");
        }
    }

    /// Whether a line that is `closes` ends something that is open.
    fn closes_something(&self, key: &str) -> bool {
        self.containers.iter().any(|container| {
            container.closes.as_deref() == Some(key)
                || container.text_openers.iter().any(|k| k == key)
        })
    }

    /// Write the paragraph in `run`.
    fn paragraph(&mut self) {
        let run = std::mem::take(&mut self.run);
        let top = self.top();
        let indent = top.indent;
        let after_list = top.previous == Previous::List;
        let on_opening_line = top.previous == Previous::Nothing
            && matches!(top.kind, ContainerKind::Item | ContainerKind::FootnoteDef);
        let item = self.item.take();
        let mut openers: Vec<String> = Vec::new();
        let mut guard = |index: usize, line: &str| {
            if index == 0 {
                openers.clear();
                if on_opening_line {
                    return item.and_then(|item| guard_item(line, item));
                }
            }
            if indent == 0 && starts_margin_element(line) {
                // Indented, it would be part of the list.
                let in_list = index == 0 && after_list;
                return Some(if in_list {
                    Guard::Escape
                } else {
                    Guard::Indent
                });
            }
            if starts_element(line, indent, self.depth) {
                return Some(Guard::Escape);
            }
            self.guard_closing(line, &mut openers)
        };
        let (text, diagnostics) = run.finish(&mut guard);
        self.diagnostics.extend(diagnostics);
        if text.is_empty() {
            self.item = item;
            return self.report("org::empty-paragraph", "Org has no empty paragraphs");
        }
        if on_opening_line {
            if !self.line_start {
                self.put(" ");
            }
        } else {
            self.begin_block(Next::Paragraph);
        }
        self.put_lines(&text);
        self.top().text_openers.extend(openers);
        self.end_block(Previous::Other);
    }

    /// Keep `line` from closing a block, unless it is meant to.
    fn guard_closing(&self, line: &str, openers: &mut Vec<String>) -> Option<Guard> {
        openers.extend(closed_by(line));
        let key = closes(line)?;
        let closes_something = openers.contains(&key) || self.closes_something(&key);
        // `\end{x}` counts anywhere in a line.
        let at = line.rfind("\\end{").map_or(0, |at| at + 1);
        closes_something.then_some(Guard::Separate(at))
    }

    fn put_lines(&mut self, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.newline();
            }
            self.put(line);
        }
    }

    /// Finish a run that goes on one line.
    fn line(&mut self, guard: &mut dyn FnMut(usize, &str) -> Option<Guard>) -> String {
        let (text, diagnostics) = std::mem::take(&mut self.run).finish(guard);
        self.diagnostics.extend(diagnostics);
        text
    }

    fn end_heading(&mut self) {
        let Some(heading) = self.heading.take() else {
            return;
        };
        let is_bare = heading.todo.is_none() && heading.priority.is_none() && !heading.commented;
        let keywords = if is_bare {
            self.todo_keywords.clone()
        } else {
            TodoKeywords::none()
        };
        let has_tags = !heading.tags.is_empty();
        let title = self.line(&mut |_, line| {
            let start = split_title(line, &keywords);
            let misread = start.todo.is_some()
                || start.priority.is_some() && heading.priority.is_none() && !heading.commented
                || start.commented && !heading.commented;
            if misread {
                Some(Guard::Separate(0))
            } else if !has_tags && split_tags(line).1.is_some() {
                Some(Guard::Separate(line.len()))
            } else {
                None
            }
        });

        let mut line = String::new();
        if let Some(todo) = &heading.todo {
            line.push_str(todo);
            line.push(' ');
            if !self.todo_keywords.contains(todo) {
                self.undefined_todo.push(todo.clone());
            }
        }
        if let Some(priority) = &heading.priority {
            line.push_str(&format!("[#{priority}] "));
        }
        if heading.commented {
            line.push_str("COMMENT ");
        }
        let start_length = line.len();
        line.push_str(&title);
        let tags = heading.tags.join(":");
        if has_tags {
            line.push_str(&format!("    :{tags}:"));
        }
        let priority_fits = heading.priority.is_none() || {
            let rest = heading.todo.as_ref().map_or(0, |todo| todo.len() + 1);
            split_title(&line[rest..start_length], &TodoKeywords::none()).priority
                == heading.priority.as_deref()
        };
        let tags_fit = !has_tags || split_tags(&line).1 == Some(tags.as_str());
        if !priority_fits || !tags_fit {
            self.not_representable("this heading's priority or tags cannot be written in Org");
        }

        if self.containers.len() > 1 {
            self.not_representable("a heading ends everything it is in");
        }
        self.begin_block(Next::Heading);
        for container in &mut self.containers {
            container.text_openers.clear();
        }
        self.put(&"*".repeat(heading.level.max(1)));
        self.put(" ");
        self.put(&line.replace('\n', " "));
        self.end_block(Previous::Heading);
    }

    /// `#+KEYWORD_NAME PARAMETERS`
    fn block_line(&mut self, line: &str, parameters: Option<&str>) {
        match parameters.filter(|p| !p.is_empty()) {
            Some(parameters) => self.put_line(&[line, " ", parameters]),
            None => self.put_line(&[line]),
        }
    }

    /// Whether a line of verbatim content is read as something else, which
    /// nothing can be done about.
    fn breaks_out(&mut self, line: &str, own_key: Option<&str>) -> bool {
        self.top().indent == 0 && is_heading(line)
            || closes(line)
                .is_some_and(|key| own_key == Some(key.as_str()) || self.closes_something(&key))
    }

    fn verbatim_lines(&mut self, content: &str, own_key: Option<&str>, escape: bool) {
        let mut breaks_out = false;
        for line in content.split('\n') {
            match needs_comma(line).filter(|_| escape) {
                Some(at) => {
                    self.put(&line[..at]);
                    self.put(",");
                    self.put(&line[at..]);
                }
                None => {
                    breaks_out |= self.breaks_out(line, own_key);
                    self.put(line);
                }
            }
            self.newline();
        }
        if breaks_out {
            self.not_representable(
                "a line of this block's content ends the block or one around it",
            );
        }
    }

    fn verbatim_block(
        &mut self,
        name: &str,
        parameters: Option<&str>,
        content: &str,
        escape: bool,
    ) {
        self.begin_block(Next::Other);
        self.block_line(&format!("#+BEGIN_{name}"), parameters);
        let key = format!("#+end_{}", name.to_lowercase());
        if !content.is_empty() {
            self.verbatim_lines(content, Some(&key), escape);
        }
        self.check_closing_line(&key);
        self.put_line(&["#+END_", name]);
        self.end_block(Previous::Other);
    }

    fn marked_lines(&mut self, marker: &str, content: &str) {
        self.begin_block(Next::Other);
        for line in content.split('\n') {
            self.put(marker);
            if !line.is_empty() {
                self.put(" ");
                self.put(line);
            }
            self.newline();
        }
        self.end_block(Previous::Other);
    }

    fn single_line_block(&mut self, parts: &[&str]) {
        self.begin_block(Next::Other);
        self.put_line(parts);
        self.end_block(Previous::Other);
    }

    fn end_verse(&mut self) {
        let run = std::mem::take(&mut self.run);
        let indent = self.top().indent;
        let key = "#+end_verse";
        if !run.is_empty() {
            let mut openers = Vec::new();
            let mut guard = |index: usize, line: &str| {
                if index == 0 {
                    openers.clear();
                    openers.push(key.to_string());
                }
                if indent == 0 && is_heading(line) {
                    return Some(Guard::Escape);
                }
                self.guard_closing(line, &mut openers)
            };
            let (text, diagnostics) = run.finish(&mut guard);
            self.diagnostics.extend(diagnostics);
            self.put_lines(&text);
            // After a break this ends the empty last line of the verse.
            self.newline();
        }
        self.check_closing_line(key);
        self.put_line(&["#+END_VERSE"]);
        self.end_block(Previous::Other);
    }

    fn start_list(&mut self, indent: usize) {
        self.begin_block(Next::List);
        let top = self.top();
        let inside_item = top.kind == ContainerKind::Item
            || top.kind == ContainerKind::Affiliated && top.indent > top.base;
        let least = top.base + usize::from(inside_item);
        let wanted = (top.base + indent).max(least);
        let is_adjacent = top.previous == Previous::List;
        let most = top.list_column.map(|column| {
            if is_adjacent {
                column.checked_sub(1)
            } else {
                Some(column)
            }
        });
        let column = match most {
            None => wanted,
            Some(most) => match most.filter(|most| *most >= least) {
                Some(most) => wanted.min(most),
                None => {
                    self.not_representable("a list directly after a list here reads as one list");
                    least
                }
            },
        };
        self.open(Container::new(ContainerKind::List, column));
    }

    fn end_list(&mut self) {
        let Some(list) = self.close() else {
            return;
        };
        let top = self.top();
        if top.kind != ContainerKind::Plain {
            top.indent = top.indent.min(list.base);
            top.list_column = Some(list.base);
        }
        self.end_block(Previous::List);
    }

    fn start_item(
        &mut self,
        bullet: Cow<'_, str>,
        counter: Option<&str>,
        checkbox: Option<CheckboxState>,
    ) {
        self.end_line();
        let list = self.top();
        let is_first = std::mem::replace(&mut list.previous, Previous::Other) == Previous::Nothing;
        let mut bullet = bullet;
        if bullet == "*" && list.indent == 0 {
            // At the margin this would be a heading. A list already started
            // there cannot be moved.
            if is_first {
                list.indent = 1;
                list.base = 1;
            } else {
                bullet = Cow::Borrowed("-");
                self.not_representable("a `*` bullet cannot be at the margin; written as `-`");
            }
        }
        let column = self.top().indent;
        self.put(&bullet);
        let mut item = Container::new(ContainerKind::Item, column);
        item.indent += bullet.len() + 1;
        self.open(item);
        if let Some(counter) = counter {
            self.put(&format!(" [@{counter}]"));
        }
        match checkbox {
            Some(CheckboxState::Unchecked) => self.put(" [ ]"),
            Some(CheckboxState::Checked) => self.put(" [X]"),
            Some(CheckboxState::Partial) => self.put(" [-]"),
            None => {}
        }
        self.item = Some(ItemLine {
            ordered: bullet.len() > 1,
            marked: counter.is_some() || checkbox.is_some(),
        });
        if self.depth > MAX_DEPTH {
            self.report(
                "org::nested-too-deep",
                "lists nested this deep read back as text",
            );
        }
    }

    fn end_item_tag(&mut self) {
        let item = self.item.unwrap_or(ItemLine {
            ordered: false,
            marked: true,
        });
        let guard_marks = |_: usize, line: &str| {
            let start = split_item(line, true);
            let misread = start.counter.is_some() || start.checkbox.is_some();
            (misread && !item.marked).then_some(Guard::Separate(0))
        };
        let tag = self.line(&mut { guard_marks });
        if tag.is_empty() || item.ordered {
            self.not_representable("only an unordered item can have a tag, which cannot be empty");
        }
        self.put(&format!(" {tag} ::"));
        self.item = Some(ItemLine {
            ordered: false,
            marked: true,
        });
    }

    fn end_cell(&mut self) {
        let cell = self.line(&mut |_, _| None);
        let cell = cell.trim_matches([' ', '\t']);
        let length = cell.chars().count();
        if self.widths.len() <= self.column {
            self.widths.resize(self.column + 1, 1);
        }
        let width = &mut self.widths[self.column];
        *width = length.max(*width);
        let padding = *width - length + 1;
        self.put(&format!(" {cell}{}|", " ".repeat(padding)));
        self.column += 1;
    }

    fn table_rule(&mut self, text: Option<&str>) {
        let line = match text {
            Some(text) => text.to_string(),
            None if self.widths.is_empty() => "|-|".to_string(),
            None => {
                let runs: Vec<String> = self.widths.iter().map(|w| "-".repeat(w + 2)).collect();
                format!("|{}|", runs.join("+"))
            }
        };
        self.put_line(&[&line]);
    }

    fn process(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => self.run = Run::new(Context::Paragraph),
            Event::EndParagraph => self.paragraph(),
            Event::StartHeading {
                level,
                todo,
                priority,
                commented,
                tags,
            } => {
                self.heading = Some(Heading {
                    level,
                    todo: todo.map(Cow::into_owned),
                    priority: priority.map(Cow::into_owned),
                    commented,
                    tags: tags.into_iter().map(Cow::into_owned).collect(),
                });
                self.run = Run::new(Context::Line);
            }
            Event::EndHeading => self.end_heading(),
            Event::Planning { entries } => {
                self.begin_block(Next::Planning);
                for (i, (keyword, value)) in entries.iter().enumerate() {
                    let separator = if i > 0 { " " } else { "" };
                    self.put(&format!("{separator}{keyword}: {value}").replace('\n', " "));
                }
                self.end_block(Previous::Planning);
            }
            Event::PropertyDrawer { properties } => {
                self.begin_block(Next::PropertyDrawer);
                self.put_line(&[":PROPERTIES:"]);
                for (name, value) in &properties {
                    if value.is_empty() {
                        self.put_line(&[":", name, ":"]);
                    } else {
                        self.put_line(&[":", name, ": ", value]);
                    }
                }
                self.check_closing_line(":end:");
                self.put_line(&[":END:"]);
                self.end_block(Previous::Other);
            }
            Event::StartDrawer { name } => {
                self.begin_block(Next::Other);
                self.put_line(&[":", &name, ":"]);
                self.open_delimited(":end:".to_string());
            }
            Event::EndDrawer => self.close_delimited(&[":END:"]),
            Event::StartGreaterBlock { name, parameters } => {
                self.begin_block(Next::Other);
                self.block_line(&format!("#+BEGIN_{name}"), parameters.as_deref());
                self.open_delimited(format!("#+end_{}", name.to_lowercase()));
                self.block_names.push(name.into_owned());
            }
            Event::EndGreaterBlock => {
                let name = self.block_names.pop().unwrap_or_default();
                self.close_delimited(&["#+END_", &name]);
            }
            Event::StartDynamicBlock { arguments } => {
                self.begin_block(Next::Other);
                self.block_line("#+BEGIN:", Some(&arguments));
                self.open_delimited("#+end:".to_string());
            }
            Event::EndDynamicBlock => self.close_delimited(&["#+END:"]),
            Event::CodeBlock {
                language,
                header_args,
                content,
            } => {
                let parameters = match (&language, &header_args) {
                    (Some(language), Some(args)) => Some(format!("{language} {args}")),
                    (Some(only), None) | (None, Some(only)) => Some(only.to_string()),
                    (None, None) => None,
                };
                self.verbatim_block("SRC", parameters.as_deref(), &content, true);
            }
            Event::Example {
                parameters,
                content,
            } => self.verbatim_block("EXAMPLE", parameters.as_deref(), &content, true),
            Event::RawBlock {
                format,
                parameters,
                content,
            } => {
                let parameters = match &parameters {
                    Some(parameters) => Cow::Owned(format!("{format} {parameters}")),
                    None => format,
                };
                self.verbatim_block("EXPORT", Some(&parameters), &content, true);
            }
            Event::CommentBlock {
                parameters,
                content,
            } => self.verbatim_block("COMMENT", parameters.as_deref(), &content, false),
            Event::StartVerse { parameters } => {
                self.begin_block(Next::Other);
                self.block_line("#+BEGIN_VERSE", parameters.as_deref());
                self.run = Run::new(Context::Verse);
            }
            Event::EndVerse => self.end_verse(),
            Event::FixedWidth(content) => self.marked_lines(":", &content),
            Event::Comment(content) => self.marked_lines("#", &content),
            Event::LatexEnvironment(source) => {
                self.begin_block(Next::Other);
                self.verbatim_lines(&source, None, false);
                self.end_block(Previous::Other);
            }
            Event::TableEl(source) => {
                self.begin_block(Next::Other);
                self.verbatim_lines(&source, None, false);
                self.end_block(Previous::Other);
            }
            Event::HorizontalRule => self.single_line_block(&["-----"]),
            Event::Keyword { key, value } => {
                self.begin_block(Next::Keyword);
                let line = if value.is_empty() {
                    format!("#+{key}:")
                } else {
                    format!("#+{key}: {value}")
                };
                self.put_line(&[&line]);
                self.todo_keywords.note(&key, &value);
                self.end_block(if is_affiliated(&line) {
                    Previous::AffiliatedKeyword
                } else {
                    Previous::Keyword
                });
            }
            Event::CallLine(value) => self.single_line_block(&["#+CALL: ", &value]),
            Event::Clock(value) => self.single_line_block(&["CLOCK: ", &value]),
            Event::DiarySexp(value) => self.single_line_block(&[&value]),
            Event::StartList { indent, .. } => self.start_list(indent),
            Event::EndList => self.end_list(),
            Event::StartListItem {
                bullet,
                counter,
                checkbox,
            } => self.start_item(bullet, counter.as_deref(), checkbox),
            Event::EndListItem => {
                self.close();
            }
            Event::StartItemTag => self.run = Run::new(Context::Line),
            Event::EndItemTag => self.end_item_tag(),
            Event::StartTable => {
                self.begin_block(Next::Other);
                self.widths.clear();
            }
            Event::EndTable => self.end_block(Previous::Other),
            Event::StartTableRow => {
                self.column = 0;
                self.put("|");
            }
            Event::EndTableRow => self.end_line(),
            Event::TableRule { text } => self.table_rule(text.as_deref()),
            Event::StartTableCell => self.run = Run::new(Context::Cell),
            Event::EndTableCell => self.end_cell(),
            Event::TableFormula { value } => self.put_line(&["#+TBLFM: ", &value]),
            Event::StartBlockFootnoteDef { label } => {
                self.begin_block(Next::FootnoteDef);
                if self.top().indent > 0 {
                    self.not_representable("a footnote definition has to be at the margin");
                }
                self.put(&format!("[fn:{label}]"));
                let indent = self.top().indent;
                self.open(Container::new(ContainerKind::FootnoteDef, indent));
            }
            Event::EndBlockFootnoteDef => {
                self.close();
                self.end_block(Previous::FootnoteDef);
            }
            Event::StartAffiliated => {
                // The element could be any kind; a list after a list is the
                // only case where that matters, and the keywords separate them.
                self.begin_block(Next::Other);
                let top = self.top();
                let mut container = Container::new(ContainerKind::Affiliated, top.indent);
                container.base = top.base;
                container.list_column = top.list_column;
                self.open(container);
            }
            Event::EndAffiliated => {
                let Some(closed) = self.close() else {
                    return;
                };
                let top = self.top();
                if top.kind != ContainerKind::Plain {
                    top.indent = closed.indent;
                    top.list_column = closed.list_column;
                }
                self.end_block(closed.previous);
            }
            Event::StartCaption { short } => {
                self.short_caption = short.map(Cow::into_owned);
                self.run = Run::new(Context::Caption);
            }
            Event::EndCaption => {
                let caption = self.line(&mut |_, _| None);
                let short = self.short_caption.take();
                let short = short.map_or(String::new(), |short| format!("[{short}]"));
                self.put_line(&["#+CAPTION", &short, ": ", &caption]);
            }
            Event::AffiliatedKeyword { key, option, value } => {
                self.end_line();
                let option = option.map_or(String::new(), |o| format!("[{o}]"));
                self.put_line(&["#+", &key, &option, ": ", &value]);
            }
            inline => self.run.push(inline),
        }
    }
}

/// Keep the text on the line of an item from being read as a counter, checkbox
/// or tag.
fn guard_item(line: &str, item: ItemLine) -> Option<Guard> {
    let start = split_item(line, item.ordered);
    if !item.marked && (start.counter.is_some() || start.checkbox.is_some()) {
        return Some(Guard::Separate(0));
    }
    let at = tag_separator(line).filter(|_| !item.ordered)?;
    Some(Guard::Separate(at + 1))
}
