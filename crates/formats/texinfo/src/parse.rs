//! The Texinfo parser.
//!
//! [`Machine`] reads the input line by line, as Texinfo processors do, and reports each construct
//! to a [`Sink`] the moment it is recognized. It never looks past the current line: its state is
//! the stack of open blocks, the open text-holding construct, the stack of open braces, and what
//! an open footnote interrupts. `parse()`, `events()` and `StreamingParser` differ only in the
//! sink.
//!
//! Malformed input follows `texi2any`: an unclosed brace command ends with its paragraph (or its
//! line, for line commands), and an unclosed block or footnote ends at the `@end` of an enclosing
//! block, at the next sectioning command, or at the end of the document.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::builder::Builder;
use crate::sink::Sink;

/// Parse Texinfo source. Never fails: malformed input is kept, and reported as diagnostics.
pub fn parse(input: &str) -> (TexinfoDoc, Vec<Diagnostic>) {
    parse_bytes(input.as_bytes())
}

/// Like [`parse`], for input that may not be UTF-8: invalid bytes become U+FFFD, with a
/// diagnostic. `@documentencoding` is not acted on.
pub fn parse_bytes(input: &[u8]) -> (TexinfoDoc, Vec<Diagnostic>) {
    let mut builder = Builder::default();
    let mut machine = Machine::default();
    let mut pos = 0;
    while let Some(line) = next_line(input, pos) {
        let text = String::from_utf8_lossy(line);
        if let Err(error) = std::str::from_utf8(line) {
            let at = pos + error.valid_up_to();
            let len = error
                .error_len()
                .unwrap_or(line.len() - error.valid_up_to());
            builder.diagnostic(
                "texinfo::invalid-utf8",
                "input is not UTF-8 here, and bytes were replaced",
                Span::new(at, at + len),
            );
        }
        machine.line(&text, pos, &mut builder);
        pos += line.len();
    }
    machine.finish(&mut builder);
    let diagnostics = std::mem::take(&mut builder.diagnostics);
    (builder.finish(Span::new(0, input.len())), diagnostics)
}

/// The line starting at `pos`, with its `\n`; `None` at the end of the input.
pub(crate) fn next_line(input: &[u8], pos: usize) -> Option<&[u8]> {
    let rest = &input[pos..];
    if rest.is_empty() {
        return None;
    }
    let len = rest
        .iter()
        .position(|&b| b == b'\n')
        .map_or(rest.len(), |n| n + 1);
    Some(&rest[..len])
}

// ── Command tables ───────────────────────────────────────────────────────────

/// Line commands with a running-text argument, besides headings and `@def...x`.
const TEXT_LINES: &[&str] = &[
    "settitle",
    "title",
    "subtitle",
    "author",
    "shorttitlepage",
    "center",
    "exdent",
    "nodedescription",
    "xrefname",
    "defline",
    "deftypeline",
];

/// Predefined index entry commands; `@defindex` adds more.
const INDEX_COMMANDS: &[&str] = &[
    "cindex", "cpindex", "findex", "fnindex", "kindex", "kyindex", "pgindex", "pindex", "tindex",
    "tpindex", "vindex", "vrindex",
];

/// Line commands whose argument is not running text.
const DIRECTIVES: &[&str] = &[
    "afivepaper",
    "afourlatex",
    "afourpaper",
    "afourwide",
    "alias",
    "allowcodebreaks",
    "bsixpaper",
    "c",
    "clear",
    "clickstyle",
    "codequotebacktick",
    "codequoteundirected",
    "comment",
    "contents",
    "defcodeindex",
    "defindex",
    "definfoenclose",
    "deftypefnnewline",
    "dircategory",
    "documentencoding",
    "documentlanguage",
    "evenfooting",
    "evenfootingmarks",
    "evenheading",
    "evenheadingmarks",
    "everyfooting",
    "everyfootingmarks",
    "everyheading",
    "everyheadingmarks",
    "exampleindent",
    "finalout",
    "firstparagraphindent",
    "fonttextsize",
    "footnotestyle",
    "frenchspacing",
    "headings",
    "include",
    "insertcopying",
    "kbdinputstyle",
    "listoffloats",
    "lowersections",
    "maketitle",
    "microtype",
    "need",
    "novalidate",
    "oddfooting",
    "oddfootingmarks",
    "oddheading",
    "oddheadingmarks",
    "page",
    "pagesizes",
    "paragraphindent",
    "printindex",
    "raisesections",
    "set",
    "setchapternewpage",
    "setcontentsaftertitlepage",
    "setfilename",
    "setshortcontentsaftertitlepage",
    "shortcontents",
    "smallbook",
    "sp",
    "summarycontents",
    "syncodeindex",
    "synindex",
    "unmacro",
    "urefbreakstyle",
    "verbatiminclude",
    "vskip",
    "xrefautomaticsectiontitle",
];

fn is_text_line(name: &str) -> bool {
    TEXT_LINES.contains(&name)
        || INDEX_COMMANDS.contains(&name)
        || name
            .strip_suffix('x')
            .and_then(Environment::from_name)
            .is_some_and(Environment::is_definition)
}

/// Whether `name` only works at the start of a line.
fn is_line_command(name: &str) -> bool {
    matches!(
        name,
        "end"
            | "bye"
            | "node"
            | "item"
            | "itemx"
            | "headitem"
            | "tab"
            | "noindent"
            | "indent"
            | "itemize"
            | "enumerate"
            | "multitable"
    ) || DIRECTIVES.contains(&name)
        || is_text_line(name)
        || HeadingKind::from_command(name).is_some()
        || Environment::from_name(name).is_some()
        || Conditional::from_name(name).is_some()
        || TableCommand::from_name(name).is_some()
        || RawCommand::from_name(name).is_some()
}

// ── Lexical helpers ──────────────────────────────────────────────────────────

/// Texinfo's whitespace is ASCII only; other Unicode spaces are ordinary characters.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// The first position from `pos` on that is not whitespace.
fn skip_space(s: &str, pos: usize) -> usize {
    s.len() - s[pos..].trim_start_matches(is_space).len()
}

/// The alphabetic command at `pos` (which must be a character boundary), and where it ends.
fn command_at(s: &str, pos: usize) -> Option<(&str, usize)> {
    let rest = s[pos..].strip_prefix('@')?;
    if !rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(rest.len());
    Some((&rest[..len], pos + 1 + len))
}

/// The block name on an `@end` line (without surrounding space), and where it ends.
fn end_target(s: &str, after_end: usize) -> Option<(&str, usize)> {
    let start = skip_space(s, after_end);
    let len = s[start..]
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(s.len() - start);
    (start > after_end && len > 0).then(|| (&s[start..start + len], start + len))
}

/// The argument of a line command, which starts at `start`, and where a comment follows it.
fn split_comment(text: &str, start: usize) -> (&str, Option<usize>) {
    let mut at = start;
    while let Some(n) = text[at..].find('@') {
        at += n;
        match command_at(text, at) {
            Some(("c" | "comment", _)) => return (trim(&text[start..at]), Some(at)),
            Some((_, after)) => at = after,
            // An escape: the next character does not start a command.
            None => at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8),
        }
    }
    (trim(&text[start..]), None)
}

/// Trim the end of a line, unless that would break up a final `@ `.
fn trim_line_end(line: &str) -> usize {
    let trimmed = line.trim_end_matches(is_space).len();
    let at_signs = line[..trimmed]
        .bytes()
        .rev()
        .take_while(|&b| b == b'@')
        .count();
    if trimmed < line.len() && at_signs % 2 == 1 {
        trimmed + 1
    } else {
        trimmed
    }
}

/// An `@end` for the open raw block that does not start its line: the length of the content
/// before it, and where it starts and ends. Only blocks whose content is read as Texinfo have it.
fn end_within_raw_line(text: &str, raw: &OpenRawBlock) -> Option<(usize, usize, usize)> {
    use RawCommand::*;
    if matches!(raw.command, Verbatim | Ignore | Macro | RMacro | LineMacro) {
        return None;
    }
    let mut at = 0;
    while let Some(n) = text[at..].find('@') {
        at += n;
        at = match command_at(text, at) {
            Some(("c" | "comment", _)) => return None,
            Some(("end", after)) => {
                if let Some((target, end)) = end_target(text, after)
                    && target == raw.command.name()
                {
                    return Some((trim_line_end(&text[..at]), at, end));
                }
                after
            }
            Some((_, after)) => after,
            // An escape: the next character does not start a command.
            None => at + 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8),
        };
    }
    None
}

struct MenuEntryParts<'a> {
    name: Option<&'a str>,
    node: &'a str,
    separator: &'a str,
    /// Where the description starts.
    end: usize,
}

/// Split a menu entry; `start` is just after its `* `.
fn menu_entry(line: &str, start: usize) -> Option<MenuEntryParts<'_>> {
    let bytes = line.as_bytes();
    let mut colon = start;
    let mut braces = 0usize;
    loop {
        match bytes.get(colon)? {
            b'@' => colon += 1,
            b'{' => braces += 1,
            b'}' => braces = braces.saturating_sub(1),
            b':' if braces == 0 => break,
            _ => {}
        }
        colon += 1;
    }
    let name = &line[start..colon];
    if trim(name).is_empty() {
        return None;
    }
    if bytes.get(colon + 1) == Some(&b':') {
        let end = skip_space(line, colon + 2);
        return Some(MenuEntryParts {
            name: None,
            node: name,
            separator: &line[colon..end],
            end,
        });
    }
    let node_start = skip_space(line, colon + 1);
    let mut node_end = node_start;
    if bytes.get(node_start) == Some(&b'(') {
        node_end += line[node_start..].find(')').unwrap_or(0);
    }
    while let Some(b) = bytes.get(node_end) {
        let next_is_space = bytes.get(node_end + 1).is_none_or(|b| is_space(*b as char));
        if matches!(b, b'\t' | b',') || (*b == b'.' && next_is_space) {
            break;
        }
        node_end += 1;
    }
    if node_end == node_start {
        return None;
    }
    let terminator = usize::from(node_end < line.len());
    let end = skip_space(line, node_end + terminator);
    Some(MenuEntryParts {
        name: Some(name),
        node: &line[node_start..node_end],
        separator: &line[node_end..end],
        end,
    })
}

// ── Parser state ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum BlockKind {
    Environment(Environment),
    List {
        ordered: bool,
        in_item: bool,
    },
    DefinitionList {
        command: TableCommand,
        in_item: bool,
        /// Nothing has followed the item's terms yet, so an `@itemx` still adds to them.
        in_terms: bool,
    },
    Table {
        in_row: bool,
    },
}

impl BlockKind {
    fn name(self) -> &'static str {
        match self {
            BlockKind::Environment(command) => command.name(),
            BlockKind::List { ordered: true, .. } => "enumerate",
            BlockKind::List { ordered: false, .. } => "itemize",
            BlockKind::DefinitionList { command, .. } => command.name(),
            BlockKind::Table { .. } => "multitable",
        }
    }
}

struct OpenBlock {
    kind: BlockKind,
    /// Whether text directly inside is preformatted.
    preformatted: bool,
}

/// The open construct that holds text.
#[derive(Clone, Copy, PartialEq, Default)]
enum Leaf {
    #[default]
    None,
    Paragraph,
    Preformatted,
    MenuEntry,
    // The rest end with their line, though a footnote in them may go on for several.
    Heading,
    /// `definition`: braces group words, and `@` at the end of the line continues it.
    TextLine {
        definition: bool,
    },
    Argument {
        definition: bool,
    },
    Term,
}

impl Leaf {
    fn is_preformatted(self) -> bool {
        matches!(self, Leaf::Preformatted | Leaf::MenuEntry)
    }

    /// Whether the text is the argument of a line command.
    fn ends_with_line(self) -> bool {
        !matches!(self, Leaf::None | Leaf::Paragraph) && !self.is_preformatted()
    }

    fn is_definition(self) -> bool {
        matches!(
            self,
            Leaf::TextLine { definition: true } | Leaf::Argument { definition: true }
        )
    }
}

/// An open brace.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Styled,
    /// How many more commas separate arguments.
    Command {
        commas: usize,
    },
    Accent,
    Group,
    Unknown,
}

/// Text that has been interrupted, and goes on after what interrupts it.
struct Interrupted {
    by: Interruption,
    leaf: Leaf,
    frames: Vec<Frame>,
}

#[derive(Clone, Copy, PartialEq)]
enum Interruption {
    /// A [`NoteCommand`], opened when there were this many open blocks.
    Note(usize),
    /// An index entry, whose text is a leaf within the leaf.
    IndexEntry,
}

struct OpenRawBlock {
    command: RawCommand,
    /// Blocks of the same command open inside this one.
    depth: usize,
}

struct OpenRawInline {
    kind: RawInlineKind,
    content: String,
    start: usize,
}

enum RawInlineKind {
    Verb(char),
    /// Counts the braces open in the content.
    Raw(RawInlineCommand, usize),
}

/// What became of the line break after the text last scanned.
#[derive(Clone, Copy, PartialEq, Default)]
enum LineEnd {
    #[default]
    Plain,
    /// Part of an `@` command that ends the line.
    Symbol,
    /// Part of a comment.
    Directive,
}

/// What to do with a line, or the rest of it.
enum Flow {
    Done,
    /// No block-level command: it is text.
    Text,
    /// Go on from this position. `line_start` tells whether commands that need to start a line
    /// are recognized there.
    Continue {
        at: usize,
        line_start: bool,
    },
    /// The open text goes on from this position.
    Resume(usize),
}

/// A line of input. Positions within the parser are relative to `src`.
#[derive(Clone, Copy)]
struct Line<'a> {
    /// With the line terminator.
    src: &'a str,
    /// Without the line terminator.
    text: &'a str,
    /// Length of `text` without the space at its end.
    trimmed: usize,
    /// Offset of the line in the input.
    base: usize,
}

impl Line<'_> {
    /// The line terminator.
    fn break_span(&self) -> Span {
        self.span(self.text.len(), self.src.len())
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.base + start, self.base + end)
    }
}

#[derive(Default)]
pub(crate) struct Machine {
    blocks: Vec<OpenBlock>,
    /// How many blocks of each name are in `blocks`, so that a stray `@end` costs no search.
    open_names: HashMap<&'static str, usize>,
    leaf: Leaf,
    frames: Vec<Frame>,
    interrupted: Vec<Interrupted>,
    /// Conditionals without their `@end` so far. They have no bearing on the structure.
    conditionals: Vec<Conditional>,
    raw_block: Option<OpenRawBlock>,
    raw_inline: Option<OpenRawInline>,
    /// A line break seen but not reported: it counts only if more text follows.
    soft_break: Option<Span>,
    /// Whitespace here is ignored, because an argument has just begun.
    at_argument_start: bool,
    line_end: LineEnd,
    /// The previous line was a definition line continued with a final `@`.
    continued: bool,
    /// Index entry commands defined with `@defindex` and `@defcodeindex`.
    index_commands: HashSet<String>,
    /// Something other than empty lines has been read.
    started: bool,
    after_bye: bool,
    /// End of the last syntax reported, where constructs without closing syntax end.
    last_end: usize,
}

/// What follows a line command, given where there is a comment after its argument.
fn after_argument(comment: Option<usize>) -> Flow {
    comment.map_or(Flow::Done, |at| Flow::Continue {
        at,
        line_start: true,
    })
}

impl Machine {
    /// Note that the syntax at `span` is being reported.
    fn seen(&mut self, span: Span) -> Span {
        self.last_end = self.last_end.max(span.end);
        span
    }

    /// Where a construct without closing syntax ends.
    fn here(&self) -> Span {
        Span::new(self.last_end, self.last_end)
    }

    fn warn_here<'a>(&self, sink: &mut impl Sink<'a>, code: &'static str, message: &str) {
        sink.diagnostic(code, message, self.here());
    }

    /// Read one line. `src` includes its `\n`, which only the last line may lack.
    pub(crate) fn line<'a>(&mut self, src: &'a str, base: usize, sink: &mut impl Sink<'a>) {
        let text = src.strip_suffix('\n').unwrap_or(src);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let line = Line {
            src,
            text,
            base,
            trimmed: trim_line_end(text),
        };

        if self.after_bye {
            self.emit_directive("", text, line.span(0, src.len()), sink);
            return;
        }
        let mut rest = 0;
        if self.raw_block.is_some() {
            match self.raw_block_line(line, skip_space(text, 0), sink) {
                Some(end) => rest = end,
                None => return,
            }
        }
        let at = skip_space(text, rest);
        if at == text.len() {
            self.blank_line(line, sink);
            return;
        }
        let mut flow = if std::mem::take(&mut self.continued) {
            Flow::Resume(at)
        } else {
            Flow::Continue {
                at: rest,
                line_start: true,
            }
        };
        loop {
            flow = match flow {
                Flow::Done | Flow::Text => return,
                Flow::Resume(at) => self.scan(line, at, sink),
                Flow::Continue {
                    at: rest,
                    line_start,
                } => {
                    let at = skip_space(text, rest);
                    if at == text.len() {
                        return;
                    }
                    match self.block_line(line, at, line_start, sink) {
                        Flow::Text => self.text_line(line, rest, at, sink),
                        flow => flow,
                    }
                }
            };
        }
    }

    /// End the document, closing whatever is open.
    pub(crate) fn finish<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if self.raw_block.is_some() {
            self.warn_here(sink, "texinfo::unclosed-block", "block has no @end");
            self.raw_block = None;
            sink.end_raw_block(self.here());
        }
        self.close_all(sink);
        if !self.conditionals.is_empty() {
            self.warn_here(sink, "texinfo::unclosed-block", "conditional has no @end");
        }
    }

    // ── Block level ──────────────────────────────────────────────────────────

    /// Add a line to the open raw block. Returns where text goes on after its `@end`, if this
    /// line has it and more.
    fn raw_block_line<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let raw = self.raw_block.as_mut()?;
        let name = raw.command.name();
        match command_at(line.text, at) {
            Some(("end", after)) => {
                if let Some((target, end)) = end_target(line.text, after)
                    && target == name
                {
                    if raw.depth == 0 {
                        self.raw_block = None;
                        sink.end_raw_block(self.seen(line.span(at, end)));
                        return Some(end)
                            .filter(|&end| skip_space(line.text, end) < line.text.len());
                    }
                    raw.depth -= 1;
                }
            }
            Some((opened, _)) if opened == name => {
                use RawCommand::*;
                if matches!(raw.command, Ignore | Macro | RMacro | LineMacro) {
                    raw.depth += 1;
                }
            }
            _ => {}
        }
        if let Some((before, at, end)) = end_within_raw_line(line.text, raw) {
            self.raw_block = None;
            let text = Cow::Owned(format!("{}\n", &line.text[..before]));
            sink.raw_text(text, self.seen(line.span(0, before)));
            sink.diagnostic(
                "texinfo::misplaced-command",
                "@end should be on a line of its own",
                line.span(at, end),
            );
            sink.end_raw_block(self.seen(line.span(at, end)));
            return Some(end).filter(|&end| skip_space(line.text, end) < line.text.len());
        }
        let text = if line.src[line.text.len()..] == *"\n" {
            Cow::Borrowed(line.src)
        } else {
            Cow::Owned(format!("{}\n", line.text))
        };
        sink.raw_text(text, self.seen(line.span(0, line.src.len())));
        None
    }

    fn blank_line<'a>(&mut self, line: Line<'a>, sink: &mut impl Sink<'a>) {
        if self.leaf != Leaf::Preformatted {
            self.close_leaf(sink);
            if !self.is_preformatted() {
                return;
            }
            self.open_leaf(Leaf::Preformatted, line.span(0, 0), sink);
        }
        self.scan(line, 0, sink);
    }

    /// Whether a note is open and no block in it is.
    fn directly_in_note(&self) -> bool {
        let note = self.interrupted.iter().rev().find_map(|i| match i.by {
            Interruption::Note(blocks) => Some(blocks),
            Interruption::IndexEntry => None,
        });
        note == Some(self.blocks.len())
    }

    /// The innermost open block, unless a note inside it is open.
    fn innermost(&self) -> Option<BlockKind> {
        let block = self.blocks.last().filter(|_| !self.directly_in_note());
        block.map(|b| b.kind)
    }

    /// Whether text directly inside the innermost open block or note is preformatted.
    fn is_preformatted(&self) -> bool {
        !self.directly_in_note() && self.blocks.last().is_some_and(|b| b.preformatted)
    }

    /// Handle a line, or the rest of one, as far as it is block-level syntax.
    fn block_line<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        line_start: bool,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        let first = !std::mem::replace(&mut self.started, true);
        if first && let Some(argument) = line.text[at..].strip_prefix("\\input") {
            let span = line.span(at, line.text.len());
            self.directive("\\input", trim(argument), span, sink);
            return Flow::Done;
        }
        if line.text[at..].starts_with('}') && self.brace_closes_note() {
            self.close_note(Some(line.span(at, at + 1)), sink);
            return Flow::Resume(at + 1);
        }
        if let Some((name, after)) = command_at(line.text, at) {
            return self.command_line(line, at, name, after, line_start, sink);
        }
        let in_menu = matches!(
            self.innermost(),
            Some(BlockKind::Environment(e)) if e.is_menu()
        );
        if in_menu
            && line.text[at..].starts_with("* ")
            && let Some(entry) = menu_entry(line.text, at + 2)
        {
            self.close_leaf(sink);
            self.leaf = Leaf::MenuEntry;
            sink.start_menu_entry(
                entry.name.map(Cow::Borrowed),
                Cow::Borrowed(entry.node),
                Cow::Borrowed(entry.separator),
                self.seen(line.span(at, entry.end)),
            );
            return self.scan(line, entry.end, sink);
        }
        Flow::Text
    }

    /// Whether a closing brace at this point would end the open note.
    fn brace_closes_note(&self) -> bool {
        self.frames.is_empty()
            && self.raw_inline.is_none()
            && matches!(self.leaf, Leaf::None | Leaf::Paragraph)
            && self.directly_in_note()
    }

    fn command_line<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        name: &'a str,
        after: usize,
        line_start: bool,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        let is_index = INDEX_COMMANDS.contains(&name) || self.index_commands.contains(name);
        let conditional = Conditional::from_name(name);

        // Comments, settings, conditionals and index entries do not interrupt the text around
        // them, nor the terms of a table.
        if is_index || conditional.is_some() || matches!(name, "c" | "comment" | "set" | "clear") {
            let in_text = self.leaf != Leaf::None;
            if in_text && (self.raw_inline.is_some() || !line_start) {
                return Flow::Text;
            }
            self.flush_soft_break(sink);
            if is_index {
                if in_text {
                    self.interrupt(Interruption::IndexEntry);
                }
                return self.text_line_command(line, at, name, after, sink);
            }
        }

        if let Some((level, kind)) = HeadingKind::from_command(name) {
            if kind.is_sectioning() {
                self.close_all(sink);
            }
            self.close_leaf(sink);
            self.block_starts();
            self.leaf = Leaf::Heading;
            sink.start_heading(level, kind, self.seen(line.span(at, after)));
            return self.line_argument(line, after, sink);
        }

        match name {
            "end" if line_start || self.ends_something(line.text, after) => {
                return self.end_line(line, at, after, sink);
            }
            "end" => return Flow::Text,
            "noindent" | "indent" => {
                self.close_leaf(sink);
                self.block_starts();
                self.emit_directive(name, "", line.span(at, after), sink);
                return Flow::Continue {
                    at: after,
                    line_start: true,
                };
            }
            "item" | "itemx" | "headitem" | "tab" => {
                return self.item_line(line, at, name, after, line_start, sink);
            }
            _ => {}
        }

        if let Some(command) = Environment::from_name(name) {
            self.open_block(BlockKind::Environment(command), sink);
            sink.start_environment(command, self.seen(line.span(at, after)));
            if let ("", comment) = split_comment(line.text, after) {
                return after_argument(comment);
            }
            self.leaf = Leaf::Argument {
                definition: command.is_definition(),
            };
            let start = skip_space(line.text, after);
            sink.start_argument(self.seen(line.span(start, start)));
            return self.line_argument(line, after, sink);
        }
        if is_text_line(name) {
            self.close_leaf(sink);
            self.block_starts();
            return self.text_line_command(line, at, name, after, sink);
        }
        self.source_line_command(line, at, name, after, sink)
    }

    /// Handle a line command whose argument is kept as source.
    fn source_line_command<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        name: &'a str,
        after: usize,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        let table = TableCommand::from_name(name);
        let raw = RawCommand::from_name(name);
        let conditional = Conditional::from_name(name);
        let is_list = matches!(name, "itemize" | "enumerate" | "multitable");
        if table.is_none()
            && raw.is_none()
            && conditional.is_none()
            && !is_list
            && name != "node"
            && name != "bye"
            && !DIRECTIVES.contains(&name)
        {
            return Flow::Text;
        }
        let (argument, comment) = if matches!(name, "c" | "comment" | "bye") || raw.is_some() {
            (trim(&line.text[after..]), None)
        } else {
            split_comment(line.text, after)
        };
        let span = line.span(at, comment.unwrap_or(line.text.len()));
        let argument_source = Cow::Borrowed(argument);

        if let Some(command) = conditional {
            self.conditionals.push(command);
            let argument = Some(argument_source);
            sink.conditional(command, argument, self.seen(span));
        } else if let Some(command) = table {
            let kind = BlockKind::DefinitionList {
                command,
                in_item: false,
                in_terms: false,
            };
            self.open_block(kind, sink);
            sink.start_definition_list(command, argument_source, self.seen(span));
        } else if name == "multitable" {
            self.open_block(BlockKind::Table { in_row: false }, sink);
            sink.start_table(argument_source, self.seen(span));
        } else if is_list {
            let ordered = name == "enumerate";
            let marker = Some(argument_source).filter(|m| !m.is_empty());
            let kind = BlockKind::List {
                ordered,
                in_item: false,
            };
            self.open_block(kind, sink);
            sink.start_list(ordered, marker, self.seen(span));
        } else if let Some(command) = raw {
            self.close_leaf(sink);
            self.block_starts();
            self.raw_block = Some(OpenRawBlock { command, depth: 0 });
            sink.start_raw_block(command, argument_source, self.seen(span));
        } else if matches!(name, "c" | "comment" | "set" | "clear") {
            self.emit_directive(name, argument, span, sink);
        } else {
            if matches!(name, "node" | "bye") {
                self.close_all(sink);
                self.after_bye = name == "bye";
            }
            if matches!(name, "defindex" | "defcodeindex") {
                let index = argument.split_whitespace().next().unwrap_or("");
                self.index_commands.insert(format!("{index}index"));
            }
            self.directive(name, argument, span, sink);
        }
        after_argument(comment)
    }

    /// Report a directive as a block of its own.
    fn directive<'a>(
        &mut self,
        name: &'a str,
        argument: &'a str,
        span: Span,
        sink: &mut impl Sink<'a>,
    ) {
        self.close_leaf(sink);
        self.block_starts();
        self.emit_directive(name, argument, span, sink);
    }

    fn emit_directive<'a>(
        &mut self,
        name: &'a str,
        argument: &'a str,
        span: Span,
        sink: &mut impl Sink<'a>,
    ) {
        let (name, argument) = (Cow::Borrowed(name), Cow::Borrowed(argument));
        sink.directive(name, argument, self.seen(span));
    }

    fn text_line_command<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        name: &'a str,
        after: usize,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        self.leaf = Leaf::TextLine {
            definition: name.starts_with("def"),
        };
        sink.start_text_line(Cow::Borrowed(name), self.seen(line.span(at, after)));
        self.line_argument(line, after, sink)
    }

    /// Scan the argument of a line command whose leaf has just been opened.
    fn line_argument<'a>(
        &mut self,
        line: Line<'a>,
        after: usize,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        self.scan(line, skip_space(line.text, after), sink)
    }

    /// Whether the `@end` before `after` ends something that is open.
    fn ends_something(&self, text: &str, after: usize) -> bool {
        end_target(text, after).is_some_and(|(target, _)| {
            self.open_names.get(target).is_some_and(|&n| n > 0)
                || self.conditionals.last().is_some_and(|c| c.name() == target)
        })
    }

    fn end_line<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        after: usize,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        if let Some((target, end)) = end_target(line.text, after)
            && self.ends_something(line.text, after)
        {
            if let Some(command) = Conditional::from_name(target) {
                if self.raw_inline.is_some() {
                    return Flow::Text;
                }
                if self.leaf.ends_with_line() {
                    self.close_leaf(sink);
                }
                self.conditionals.pop();
                self.flush_soft_break(sink);
                sink.conditional(command, None, self.seen(line.span(at, end)));
            } else {
                self.close_leaf(sink);
                loop {
                    if self.directly_in_note() {
                        self.close_note(None, sink);
                    } else if self.blocks.last().is_some_and(|b| b.kind.name() != target) {
                        self.close_block(true, sink);
                    } else {
                        break;
                    }
                    self.close_leaf(sink);
                }
                self.close_item(sink);
                self.last_end = line.base + end;
                self.close_block(false, sink);
            }
            return Flow::Continue {
                at: end,
                line_start: true,
            };
        }
        let (argument, comment) = split_comment(line.text, after);
        let span = line.span(at, comment.unwrap_or(line.text.len()));
        sink.diagnostic(
            "texinfo::unmatched-end",
            "@end without a matching block",
            span,
        );
        self.directive("end", argument, span, sink);
        after_argument(comment)
    }

    /// `@item`, `@itemx`, `@headitem` or `@tab`, where the innermost block gives it meaning.
    fn item_line<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        name: &'a str,
        after: usize,
        line_start: bool,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        let span = line.span(at, after);
        let rest = Flow::Continue {
            at: after,
            line_start: false,
        };
        match self.innermost() {
            Some(BlockKind::List { ordered, .. }) if line_start && name == "item" => {
                self.close_leaf(sink);
                self.close_item(sink);
                self.set_kind(BlockKind::List {
                    ordered,
                    in_item: true,
                });
                sink.start_list_item(self.seen(span));
                return rest;
            }
            Some(BlockKind::DefinitionList {
                command, in_terms, ..
            }) if line_start && matches!(name, "item" | "itemx") => {
                self.close_leaf(sink);
                let itemx = name == "itemx";
                if !(itemx && in_terms) {
                    self.close_item(sink);
                    sink.start_definition_item(self.seen(span));
                }
                self.set_kind(BlockKind::DefinitionList {
                    command,
                    in_item: true,
                    in_terms: true,
                });
                self.leaf = Leaf::Term;
                sink.start_definition_term(itemx, self.seen(span));
                return self.line_argument(line, after, sink);
            }
            Some(BlockKind::Table { .. }) if line_start && matches!(name, "item" | "headitem") => {
                self.close_leaf(sink);
                self.close_item(sink);
                self.set_kind(BlockKind::Table { in_row: true });
                let is_header = name == "headitem";
                sink.start_table_row(is_header, self.seen(span));
                sink.start_table_cell(self.seen(span));
                return rest;
            }
            Some(BlockKind::Table { in_row: true }) if name == "tab" => {
                self.close_leaf(sink);
                sink.end_table_cell(self.here());
                sink.start_table_cell(self.seen(span));
                return rest;
            }
            _ => {}
        }
        if !line_start {
            return Flow::Text;
        }
        sink.diagnostic(
            "texinfo::misplaced-item",
            "item command outside of a list or table that takes it",
            span,
        );
        self.close_leaf(sink);
        self.block_starts();
        self.text_line_command(line, at, name, after, sink)
    }

    fn set_kind(&mut self, kind: BlockKind) {
        if let Some(block) = self.blocks.last_mut() {
            block.kind = kind;
        }
    }

    /// Note that a block other than a term is starting in the innermost open block.
    fn block_starts(&mut self) {
        if !self.directly_in_note()
            && let Some(OpenBlock {
                kind: BlockKind::DefinitionList { in_terms, .. },
                ..
            }) = self.blocks.last_mut()
        {
            *in_terms = false;
        }
    }

    /// Make ready for a block that the caller then reports.
    fn open_block<'a>(&mut self, kind: BlockKind, sink: &mut impl Sink<'a>) {
        self.close_leaf(sink);
        self.block_starts();
        let preformatted = match kind {
            BlockKind::Environment(command) => command.preformats_text(self.is_preformatted()),
            _ => false,
        };
        *self.open_names.entry(kind.name()).or_default() += 1;
        self.blocks.push(OpenBlock { kind, preformatted });
    }

    /// Close the innermost block; `missing_end` if that is for want of its `@end`.
    fn close_block<'a>(&mut self, missing_end: bool, sink: &mut impl Sink<'a>) {
        self.close_item(sink);
        let Some(OpenBlock { kind, .. }) = self.blocks.pop() else {
            return;
        };
        if missing_end {
            self.warn_here(sink, "texinfo::unclosed-block", "block has no @end");
        }
        if let Some(count) = self.open_names.get_mut(kind.name()) {
            *count -= 1;
        }
        match kind {
            BlockKind::Environment(_) => sink.end_environment(self.here()),
            BlockKind::List { .. } => sink.end_list(self.here()),
            BlockKind::DefinitionList { .. } => sink.end_definition_list(self.here()),
            BlockKind::Table { .. } => sink.end_table(self.here()),
        }
    }

    /// Close the open item or row of the innermost block, if it has one.
    fn close_item<'a>(&mut self, sink: &mut impl Sink<'a>) {
        let Some(block) = self.blocks.last_mut() else {
            return;
        };
        match &mut block.kind {
            BlockKind::List { in_item, .. } if *in_item => {
                *in_item = false;
                sink.end_list_item(self.here());
            }
            BlockKind::DefinitionList { in_item, .. } if *in_item => {
                *in_item = false;
                sink.end_definition_item(self.here());
            }
            BlockKind::Table { in_row } if *in_row => {
                *in_row = false;
                sink.end_table_cell(self.here());
                sink.end_table_row(self.here());
            }
            _ => {}
        }
    }

    /// Close everything that is open, as a sectioning command does.
    fn close_all<'a>(&mut self, sink: &mut impl Sink<'a>) {
        loop {
            self.close_leaf(sink);
            if self.directly_in_note() {
                self.close_note(None, sink);
            } else if !self.blocks.is_empty() {
                self.close_block(true, sink);
            } else {
                break;
            }
        }
    }

    /// Set the open text aside for something inside it.
    fn interrupt(&mut self, by: Interruption) {
        self.interrupted.push(Interrupted {
            by,
            leaf: std::mem::take(&mut self.leaf),
            frames: std::mem::take(&mut self.frames),
        });
    }

    /// Take up the text that was interrupted last.
    fn resume(&mut self) {
        if let Some(text) = self.interrupted.pop() {
            self.leaf = text.leaf;
            self.frames = text.frames;
        }
    }

    /// Close the note, which must have no open block in it. `brace` is where its closing brace
    /// is, if it has one.
    fn close_note<'a>(&mut self, brace: Option<Span>, sink: &mut impl Sink<'a>) {
        self.close_leaf(sink);
        self.resume();
        if let Some(span) = brace {
            sink.end_note(self.seen(span));
            return;
        }
        self.warn_here(sink, "texinfo::unclosed-brace", "missing closing brace");
        sink.end_note(self.here());
        if self.leaf.is_preformatted() {
            self.soft_break = Some(Span::new(self.last_end, self.last_end));
        }
    }

    // ── Text ─────────────────────────────────────────────────────────────────

    fn open_leaf<'a>(&mut self, leaf: Leaf, span: Span, sink: &mut impl Sink<'a>) {
        self.block_starts();
        self.leaf = leaf;
        let span = self.seen(span);
        match leaf {
            Leaf::Preformatted => sink.start_preformatted(span),
            _ => sink.start_paragraph(span),
        }
    }

    /// Close the open text, and the text it interrupts, up to the innermost block or note.
    fn close_leaf<'a>(&mut self, sink: &mut impl Sink<'a>) {
        while self.leaf != Leaf::None {
            self.close_innermost_leaf(sink);
        }
    }

    fn close_innermost_leaf<'a>(&mut self, sink: &mut impl Sink<'a>) {
        let unclosed = self.raw_inline.is_some() || !self.frames.is_empty();
        self.close_raw_inline(sink);
        while !self.frames.is_empty() {
            // Its text ends without a closing brace.
            self.warn_here(sink, "texinfo::unclosed-brace", "missing closing brace");
            self.end_frame(self.here(), sink);
        }
        let line_break = self.soft_break.take();
        if (unclosed || line_break.is_some()) && self.leaf.is_preformatted() {
            // The line break belongs after the brace that is missing.
            let span = line_break.unwrap_or(Span::new(self.last_end, self.last_end));
            sink.text(Cow::Borrowed("\n"), self.seen(span));
        }
        self.at_argument_start = false;
        self.continued = false;
        let end = self.here();
        match std::mem::take(&mut self.leaf) {
            Leaf::None => return,
            Leaf::Paragraph => sink.end_paragraph(end),
            Leaf::Preformatted => sink.end_preformatted(end),
            Leaf::MenuEntry => sink.end_menu_entry(end),
            Leaf::Heading => sink.end_heading(end),
            Leaf::TextLine { .. } => sink.end_text_line(end),
            Leaf::Argument { .. } => sink.end_argument(end),
            Leaf::Term => sink.end_definition_term(end),
        }
        let last = self.interrupted.last().map(|i| i.by);
        if last == Some(Interruption::IndexEntry) {
            self.resume();
        }
    }

    /// Handle text at `at`, with what may be space that counts from `rest` on.
    fn text_line<'a>(
        &mut self,
        line: Line<'a>,
        rest: usize,
        at: usize,
        sink: &mut impl Sink<'a>,
    ) -> Flow {
        if self.leaf == Leaf::None {
            if self.is_preformatted() {
                self.open_leaf(Leaf::Preformatted, line.span(rest, rest), sink);
            } else {
                self.open_leaf(Leaf::Paragraph, line.span(at, at), sink);
            }
        }
        // Leading space counts in preformatted text and in what is kept as source.
        let counts = self.raw_inline.is_some() || self.leaf.is_preformatted();
        self.scan(line, if counts { rest } else { at }, sink)
    }

    /// Scan the open text from `at` on.
    fn scan<'a>(&mut self, line: Line<'a>, at: usize, sink: &mut impl Sink<'a>) -> Flow {
        match self.inline(line, at, self.leaf.is_preformatted(), sink) {
            Some(flow) => flow,
            None => {
                self.end_of_line(line, sink);
                Flow::Done
            }
        }
    }

    fn end_of_line<'a>(&mut self, line: Line<'a>, sink: &mut impl Sink<'a>) {
        let line_break = (self.line_end == LineEnd::Plain).then_some(line.break_span());
        match self.leaf {
            Leaf::None | Leaf::Preformatted | Leaf::MenuEntry => {}
            Leaf::Paragraph => self.soft_break = line_break,
            leaf if leaf.is_definition() && self.line_end == LineEnd::Symbol => {
                self.continued = true;
            }
            _ => self.close_innermost_leaf(sink),
        }
    }

    fn flush_soft_break<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if let Some(span) = self.soft_break.take()
            && !self.at_argument_start
        {
            let span = self.seen(span);
            if self.leaf.is_preformatted() {
                sink.text(Cow::Borrowed("\n"), span);
            } else {
                sink.soft_break(span);
            }
        }
    }

    /// Close the innermost frame, whose closing syntax is at `span`.
    fn end_frame<'a>(&mut self, span: Span, sink: &mut impl Sink<'a>) {
        let span = self.seen(span);
        match self.frames.pop() {
            Some(Frame::Styled) => sink.end_styled(span),
            Some(Frame::Command { .. }) => sink.end_command(span),
            Some(Frame::Accent) => sink.end_accent(span),
            Some(Frame::Group) => sink.end_group(span),
            Some(Frame::Unknown) => sink.end_unknown(span),
            None => {}
        }
    }

    fn close_raw_inline<'a>(&mut self, sink: &mut impl Sink<'a>) {
        if let Some(raw) = &mut self.raw_inline {
            if let RawInlineKind::Raw(_, depth) = raw.kind {
                complete_raw(&mut raw.content, depth);
            }
            self.warn_here(sink, "texinfo::unclosed-brace", "missing closing brace");
            self.emit_raw_inline(self.last_end, sink);
        }
    }

    fn emit_raw_inline<'a>(&mut self, end: usize, sink: &mut impl Sink<'a>) {
        if let Some(raw) = self.raw_inline.take() {
            let content = Cow::Owned(raw.content);
            let span = self.seen(Span::new(raw.start, end));
            match raw.kind {
                RawInlineKind::Verb(delimiter) => sink.verb(delimiter, content, span),
                RawInlineKind::Raw(command, _) => sink.raw(command, content, span),
            }
        }
    }

    /// Add text to the open raw inline command. Returns where text goes on after it, or `None`
    /// if it does not end in this line.
    fn raw_inline_text<'a>(
        &mut self,
        line: Line<'a>,
        start: usize,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let raw = self.raw_inline.as_mut()?;
        let text = &line.text[start..end];
        // The length of the content, and with the closing syntax.
        let found = match &mut raw.kind {
            RawInlineKind::Verb(delimiter) => {
                let close = [*delimiter, '}'].iter().collect::<String>();
                text.find(&close).map(|n| (n, n + close.len()))
            }
            RawInlineKind::Raw(_, depth) => {
                let mut found = None;
                let mut escaped = false;
                for (n, b) in text.bytes().enumerate() {
                    match b {
                        _ if escaped => escaped = false,
                        b'@' => escaped = true,
                        b'{' => *depth += 1,
                        b'}' if *depth == 0 => {
                            found = Some((n, n + 1));
                            break;
                        }
                        b'}' => *depth -= 1,
                        _ => {}
                    }
                }
                found
            }
        };
        match found {
            Some((len, consumed)) => {
                raw.content.push_str(&text[..len]);
                self.emit_raw_inline(line.base + start + consumed, sink);
                Some(start + consumed)
            }
            None => {
                raw.content.push_str(text);
                self.last_end = self.last_end.max(line.base + end);
                None
            }
        }
    }

    /// Scan text up to the end of the line. If `preformatted`, the text includes the line break;
    /// inside braces it is held back, since it belongs after them if they turn out unclosed.
    /// Returns `None` at the end of the line, or else what to do with the rest of it.
    fn inline<'a>(
        &mut self,
        line: Line<'a>,
        start: usize,
        preformatted: bool,
        sink: &mut impl Sink<'a>,
    ) -> Option<Flow> {
        self.line_end = LineEnd::Plain;
        let end = if preformatted {
            line.text.len()
        } else {
            start.max(line.trimmed)
        };
        let text = &line.text[..end];
        let bytes = text.as_bytes();
        let mut at = start;
        if let Some(raw) = &mut self.raw_inline {
            raw.content.push('\n');
            self.soft_break = preformatted.then_some(line.break_span());
            let next = self.raw_inline_text(line, at, end, sink)?;
            at = next;
            self.soft_break = None;
        } else {
            self.flush_soft_break(sink);
        }
        let mut run = TextRun::new(at);

        while at < end {
            let byte = bytes[at];
            if self.at_argument_start {
                if is_space(byte as char) {
                    at += 1;
                    run = TextRun::new(at);
                    continue;
                }
                self.at_argument_start = false;
            }
            match byte {
                b'@' => match self.command(line, at, end, &mut run, sink) {
                    Next::At(next) => at = next,
                    Next::EndOfLine => return None,
                    Next::Flow(flow) => return Some(flow),
                },
                b'{' if self.leaf.is_definition() => {
                    run.flush(self, line, at, sink);
                    self.frames.push(Frame::Group);
                    sink.start_group(self.seen(line.span(at, at + 1)));
                    at += 1;
                    run = TextRun::new(at);
                }
                b'}' if !self.frames.is_empty() => {
                    run.flush(self, line, at, sink);
                    self.end_frame(line.span(at, at + 1), sink);
                    at += 1;
                    run = TextRun::new(at);
                }
                b'}' if self.brace_closes_note() => {
                    run.flush(self, line, at, sink);
                    self.close_note(Some(line.span(at, at + 1)), sink);
                    return Some(Flow::Resume(at + 1));
                }
                b'{' | b'}' => {
                    sink.diagnostic(
                        "texinfo::misplaced-brace",
                        "brace without a command",
                        line.span(at, at + 1),
                    );
                    at += 1;
                }
                b',' => {
                    if let Some(Frame::Command { commas }) = self.frames.last_mut()
                        && *commas > 0
                    {
                        *commas -= 1;
                        run.flush(self, line, at, sink);
                        sink.next_argument(self.seen(line.span(at, at + 1)));
                        self.at_argument_start = true;
                        run = TextRun::new(at + 1);
                    }
                    at += 1;
                }
                0x7f => {
                    run.flush(self, line, at, sink);
                    let span = line.span(at, line.text.len());
                    self.emit_directive("\u{7f}", &text[at + 1..], span, sink);
                    self.line_end = LineEnd::Directive;
                    return None;
                }
                _ => at += 1,
            }
        }
        if preformatted && !self.frames.is_empty() {
            run.flush(self, line, end, sink);
            self.soft_break = Some(line.break_span());
        } else if preformatted {
            run.flush_line(self, line, sink);
        } else {
            run.flush(self, line, end, sink);
        }
        None
    }

    /// Handle the `@` at `at`.
    fn command<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        end: usize,
        run: &mut TextRun,
        sink: &mut impl Sink<'a>,
    ) -> Next {
        let text = &line.text[..end];
        if let Some((name, after)) = command_at(text, at) {
            return self.named_command(line, at, end, name, after, run, sink);
        }
        let Some(c) = text[at + 1..].chars().next() else {
            run.flush(self, line, at, sink);
            let span = self.seen(line.span(at, line.src.len()));
            sink.symbol(SymbolKind::Newline, span);
            self.line_end = LineEnd::Symbol;
            return Next::EndOfLine;
        };
        let after = at + 1 + c.len_utf8();
        match c {
            '@' | '{' | '}' => {
                run.escape(line, at, c, after);
                return Next::At(after);
            }
            '*' => {
                run.flush(self, line, at, sink);
                sink.line_break(self.seen(line.span(at, after)));
            }
            _ if Accent::from_name(&text[at + 1..after]).is_some() => {
                run.flush(self, line, at, sink);
                let next = self.accent(line, at, end, after, sink);
                *run = TextRun::new(next.unwrap_or(after));
                return Next::At(run.start);
            }
            _ => match SymbolKind::from_name(&text[at + 1..after]) {
                Some(kind) => {
                    run.flush(self, line, at, sink);
                    sink.symbol(kind, self.seen(line.span(at, after)));
                }
                None => {
                    sink.diagnostic(
                        "texinfo::unknown-command",
                        "@ is not followed by a command name",
                        line.span(at, after),
                    );
                    return Next::At(at + 1);
                }
            },
        }
        *run = TextRun::new(after);
        Next::At(after)
    }

    /// Handle an accent command, whose name ends at `after`. Returns where text goes on, or `None`
    /// if a command that is a word has nothing to apply to.
    fn accent<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        end: usize,
        after: usize,
        sink: &mut impl Sink<'a>,
    ) -> Option<usize> {
        let text = &line.text[..end];
        let accent = Accent::from_name(&text[at + 1..after])?;
        let base_at = skip_space(text, after);
        let base = text[base_at..].chars().next();
        let braced = base == Some('{');
        let base = base.filter(|c| !matches!(c, '{' | '}' | '@' | ',' | '\u{7f}'));
        let opened = if braced { base_at + 1 } else { after };
        if !braced && base.is_none() {
            if accent.is_word() {
                return None;
            }
            sink.diagnostic(
                "texinfo::misplaced-command",
                "accent command has nothing to apply to",
                line.span(at, after),
            );
        }
        sink.start_accent(accent, braced, self.seen(line.span(at, opened)));
        if braced {
            self.frames.push(Frame::Accent);
            return Some(opened);
        }
        let mut closed = after;
        if let Some(base) = base {
            closed = base_at + base.len_utf8();
            let base = Cow::Borrowed(&text[base_at..closed]);
            sink.text(base, self.seen(line.span(base_at, closed)));
        }
        sink.end_accent(self.here());
        Some(closed)
    }

    #[allow(clippy::too_many_arguments)]
    fn named_command<'a>(
        &mut self,
        line: Line<'a>,
        at: usize,
        end: usize,
        name: &'a str,
        after: usize,
        run: &mut TextRun,
        sink: &mut impl Sink<'a>,
    ) -> Next {
        let text = &line.text[..end];
        if name == "tab"
            && self.leaf == Leaf::Paragraph
            && self.frames.is_empty()
            && matches!(self.innermost(), Some(BlockKind::Table { in_row: true }))
        {
            run.flush_trimmed(self, line, at, sink);
            return Next::Flow(Flow::Continue {
                at,
                line_start: false,
            });
        }
        if name == "end" && self.ends_something(text, after) {
            // As if it were on the next line, where it should be.
            let line_break = line.span(at, at);
            if self.leaf.is_preformatted() {
                run.flush(self, line, at, sink);
            } else {
                run.flush_trimmed(self, line, at, sink);
            }
            if self.leaf.is_preformatted() && self.frames.is_empty() {
                sink.text(Cow::Borrowed("\n"), self.seen(line_break));
            } else {
                self.soft_break = Some(line_break);
            }
            sink.diagnostic(
                "texinfo::misplaced-command",
                "@end should be on a line of its own",
                line.span(at, after),
            );
            return Next::Flow(Flow::Continue {
                at,
                line_start: true,
            });
        }
        run.flush(self, line, at, sink);
        if matches!(name, "c" | "comment") {
            let span = line.span(at, line.text.len());
            self.emit_directive(name, trim(&text[after..]), span, sink);
            self.line_end = LineEnd::Directive;
            return Next::EndOfLine;
        }

        let symbol = SymbolKind::from_name(name);
        if let Some(kind) = symbol.filter(|kind| !kind.takes_braces()) {
            sink.symbol(kind, self.seen(line.span(at, after)));
            *run = TextRun::new(after);
            return Next::At(after);
        }

        if let Some(next) = self.accent(line, at, end, after, sink) {
            *run = TextRun::new(next);
            return Next::At(next);
        }

        let brace = skip_space(text, after);
        if !text[brace..].starts_with('{') || is_line_command(name) {
            sink.diagnostic(
                "texinfo::misplaced-command",
                "command is unknown, lacks its braces, or needs a line of its own",
                line.span(at, after),
            );
            sink.start_unknown(Cow::Borrowed(name), false, self.seen(line.span(at, after)));
            *run = TextRun::new(after);
            return Next::At(after);
        }

        let inside = brace + 1;
        let raw_kind = if name == "verb" {
            let delimiter = text[inside..].chars().next().filter(|c| *c != '}');
            delimiter.map(|c| (RawInlineKind::Verb(c), inside + c.len_utf8()))
        } else {
            RawInlineCommand::from_name(name).map(|c| (RawInlineKind::Raw(c, 0), inside))
        };
        if let Some((kind, content_start)) = raw_kind {
            self.raw_inline = Some(OpenRawInline {
                kind,
                content: String::new(),
                start: line.base + at,
            });
            return match self.raw_inline_text(line, content_start, end, sink) {
                Some(next) => {
                    *run = TextRun::new(next);
                    Next::At(next)
                }
                None => {
                    if self.leaf.is_preformatted() {
                        self.soft_break = Some(line.break_span());
                    }
                    Next::EndOfLine
                }
            };
        }

        *run = TextRun::new(inside);
        let span = line.span(at, inside);
        if let Some(style) = Style::from_name(name) {
            self.frames.push(Frame::Styled);
            sink.start_styled(style, self.seen(span));
        } else if let Some(command) = NoteCommand::from_name(name) {
            sink.start_note(command, self.seen(span));
            self.interrupt(Interruption::Note(self.blocks.len()));
            return Next::Flow(Flow::Continue {
                at: inside,
                line_start: true,
            });
        } else if let Some(command) = ArgCommand::from_name(name) {
            self.frames.push(Frame::Command {
                commas: command.max_args() - 1,
            });
            sink.start_command(command, self.seen(span));
            self.at_argument_start = true;
        } else {
            let close = skip_space(text, inside);
            if let Some(kind) = symbol
                && text[close..].starts_with('}')
            {
                sink.symbol(kind, self.seen(line.span(at, close + 1)));
                *run = TextRun::new(close + 1);
                return Next::At(close + 1);
            }
            sink.diagnostic(
                "texinfo::unknown-command",
                "command is unknown, or takes no text",
                line.span(at, after),
            );
            self.frames.push(Frame::Unknown);
            sink.start_unknown(Cow::Borrowed(name), true, self.seen(span));
        }
        Next::At(inside)
    }
}

enum Next {
    At(usize),
    EndOfLine,
    /// Leave the text here.
    Flow(Flow),
}

/// Close what is open in the content of a [`RawInlineCommand`]: `depth` braces, and an `@` that
/// would escape the closing brace.
fn complete_raw(content: &mut String, depth: usize) {
    if content.bytes().rev().take_while(|&b| b == b'@').count() % 2 == 1 {
        content.push('@');
    }
    content.extend(std::iter::repeat_n('}', depth));
}

/// Text being scanned. It is borrowed from the line unless it contains an escape.
struct TextRun {
    start: usize,
    /// Decoded text up to `rest`.
    decoded: String,
    /// Where text not yet in `decoded` starts.
    rest: usize,
}

impl TextRun {
    fn new(start: usize) -> Self {
        TextRun {
            start,
            decoded: String::new(),
            rest: start,
        }
    }

    /// Add the text up to `at` and then `c`, whose escape extends to `after`.
    fn escape(&mut self, line: Line<'_>, at: usize, c: char, after: usize) {
        self.decoded.push_str(&line.text[self.rest..at]);
        self.decoded.push(c);
        self.rest = after;
    }

    /// Report the text up to `end`. The run must not be used afterwards.
    fn flush<'a>(
        &mut self,
        machine: &mut Machine,
        line: Line<'a>,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        if end > self.start {
            let rest = &line.src[self.rest..end];
            let text = if self.decoded.is_empty() {
                Cow::Borrowed(rest)
            } else {
                Cow::Owned(std::mem::take(&mut self.decoded) + rest)
            };
            sink.text(text, machine.seen(line.span(self.start, end)));
        }
    }

    /// [`flush`](Self::flush) without trailing space.
    fn flush_trimmed<'a>(
        &mut self,
        machine: &mut Machine,
        line: Line<'a>,
        end: usize,
        sink: &mut impl Sink<'a>,
    ) {
        let trimmed = line.text[self.rest..end].trim_end_matches(is_space).len();
        self.flush(machine, line, self.rest + trimmed, sink);
    }

    /// Report the text up to the end of the line, and a line break even if the input lacks it.
    fn flush_line<'a>(&mut self, machine: &mut Machine, line: Line<'a>, sink: &mut impl Sink<'a>) {
        let end = line.text.len();
        if line.src[end..] == *"\n" {
            return self.flush(machine, line, end + 1, sink);
        }
        let mut text = std::mem::take(&mut self.decoded);
        text.push_str(&line.text[self.rest..]);
        text.push('\n');
        let span = line.span(self.start, line.src.len());
        sink.text(Cow::Owned(text), machine.seen(span));
    }
}
