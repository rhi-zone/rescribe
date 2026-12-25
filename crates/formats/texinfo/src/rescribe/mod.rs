//! Translation between [`TexinfoDoc`](crate::TexinfoDoc) and rescribe's `Document`.
//!
//! Where a node cannot say everything its Texinfo construct does, its `texinfo:source` property
//! holds the construct's source. The writer uses that as long as the node still is what the
//! reader makes of the source, and otherwise goes by the node. Constructs with no counterpart
//! become raw nodes of format `texinfo`.
//!
//! Outside of code, Texinfo gives dashes and quotation marks in ASCII. Nodes hold the characters
//! meant: `---` becomes an em dash, `--` an en dash, and ` ``q'' ` and `` `q' `` get curly
//! quotation marks, `'` being an apostrophe too. The writer does the reverse, and keeps ASCII
//! characters that would be misread apart. An ASCII apostrophe is written as it is.
//!
//! Conditionals that enclose whole blocks, or part of a paragraph, become one node: raw, if for
//! one output format, or else a `div` or `span` with their contents. Others stay raw marks.

use crate::{Block, Inline, Span, TexinfoDoc};

/// Property with the Texinfo source of the whole node.
const SOURCE: &str = "texinfo:source";
/// Property with the name of the command the node came from, where the node kind leaves it open.
const COMMAND: &str = "texinfo:command";
/// [`COMMAND`] of a span for braces that group words in a definition line.
const GROUP: &str = "{";
const MATH_SOURCE: &str = "math:source";
/// Properties of a link: the source of its address, if that is more than text, and of the text
/// that `@uref`'s third argument replaces.
const URL_SOURCE: &str = "texinfo:url";
const REPLACED_TEXT: &str = "texinfo:replaced-text";
/// Property with the source of a block command's argument.
const ARGUMENT: &str = "texinfo:argument";
/// Property with the source of the blocks before the first item of a list or table.
const LEAD: &str = "texinfo:lead";
/// Property of a term, or of a block in a menu, with the source of what stands between it and
/// the one before.
const BEFORE: &str = "texinfo:before";
/// Property of a node that a conditional separates from the paragraph it goes on with.
const JOINED: &str = "texinfo:joined";
/// Property of a heading: the argument of the `@node` line before it; of a cross-reference: the
/// node it refers to.
const NODE: &str = "texinfo:node";
/// Properties of a cross-reference: its other arguments. The first is also a property of a term
/// in a menu, with the source of the entry name.
const ENTRY: &str = "texinfo:entry";
const MANUAL: &str = "texinfo:manual";
const PRINTED_MANUAL: &str = "texinfo:printed-manual";
const ADDRESS: &str = "texinfo:address";
const EXPANSION: &str = "texinfo:expansion";
const FLOAT_TYPE: &str = "texinfo:float-type";
/// Metadata: the argument of the `\input` line.
const INPUT: &str = "texinfo:input";
/// Metadata: source of the title, if it is more than text.
const TITLE_SOURCE: &str = "texinfo:title";
/// Metadata: the lines after `@bye`. Property of a menu: the blank lines at its end.
const TRAILER: &str = "texinfo:trailer";

/// Styles whose node holds its text in the `content` property.
const TEXT_STYLES: &[(crate::Style, &str)] = &[
    (crate::Style::Code, "code"),
    (crate::Style::File, "file"),
    (crate::Style::CommandName, "command"),
    (crate::Style::Option, "option"),
    (crate::Style::Env, "env"),
    (crate::Style::Samp, "samp"),
    (crate::Style::Kbd, "kbd"),
    (crate::Style::Key, "key"),
    (crate::Style::Cite, "cite"),
    (crate::Style::Typewriter, "direct_typewriter"),
    (crate::Style::NoBreak, "no_break"),
];

/// Styles whose node holds its text as children.
const CONTAINER_STYLES: &[(crate::Style, &str)] = &[
    (crate::Style::Strong, "strong"),
    (crate::Style::Emphasis, "emphasis"),
    (crate::Style::Superscript, "superscript"),
    (crate::Style::Subscript, "subscript"),
    (crate::Style::Var, "var"),
    (crate::Style::Dfn, "dfn"),
    (crate::Style::Roman, "roman"),
    (crate::Style::SmallCaps, "small_caps"),
    (crate::Style::Italic, "direct_italic"),
    (crate::Style::Bold, "direct_bold"),
];

mod read;
#[cfg(test)]
mod tests;
mod write;

pub use read::{parse, parse_with_options};
pub use write::{emit, emit_with_options};

// ── AST helpers ──────────────────────────────────────────────────────────────

fn blocks_source(blocks: Vec<Block>) -> String {
    let span = Span::NONE;
    crate::emit(&TexinfoDoc { blocks, span })
}

fn inline_source(inlines: &[Inline]) -> String {
    let source = blocks_source(vec![Block::Paragraph {
        inlines: inlines.to_vec(),
        span: Span::NONE,
    }]);
    trim_line_break(&source).to_string()
}

fn parse_blocks(source: &str) -> Vec<Block> {
    let (mut doc, _) = crate::parse(source);
    std::mem::take(&mut doc.blocks)
}

/// The text of the first paragraph in `source`.
fn parse_inlines(source: &str) -> Vec<Inline> {
    let paragraph = parse_blocks(source).into_iter().find_map(|b| match b {
        Block::Paragraph { inlines, .. } => Some(inlines),
        _ => None,
    });
    paragraph.unwrap_or_default()
}

/// The children of a menu.
fn parse_menu(source: &str) -> Vec<Block> {
    match parse_blocks(&format!("@menu\n{source}@end menu\n")).pop() {
        Some(Block::Environment { children, .. }) => children,
        _ => Vec::new(),
    }
}

/// Counts the words of a definition line, to tell which are code.
struct DefinitionWords {
    /// The words from the first of these to the second are code: classes, types and the name.
    code: (usize, usize),
    /// Whether what follows the name, the arguments, is code.
    code_after: bool,
    word: usize,
    in_word: bool,
}

impl DefinitionWords {
    /// For a line of `command`, such as `deffn` or `deffnx`.
    fn new(command: &str) -> Self {
        let command = command.strip_suffix('x').unwrap_or(command);
        let typed = command.starts_with("deftype");
        let category = matches!(
            command,
            "deffn"
                | "defvr"
                | "deftp"
                | "defcv"
                | "defop"
                | "defline"
                | "deftypefn"
                | "deftypevr"
                | "deftypecv"
                | "deftypeop"
                | "deftypeline"
        );
        let class = matches!(
            command,
            "defcv"
                | "defivar"
                | "defop"
                | "defmethod"
                | "deftypecv"
                | "deftypeivar"
                | "deftypeop"
                | "deftypemethod"
        );
        let first = usize::from(category);
        DefinitionWords {
            code: (first, first + usize::from(class) + usize::from(typed)),
            code_after: typed,
            word: 0,
            in_word: false,
        }
    }

    fn space(&mut self) {
        self.word += usize::from(std::mem::take(&mut self.in_word));
    }

    /// Note something other than space. Returns whether it is code.
    fn content(&mut self) -> bool {
        self.in_word = true;
        let (first, last) = self.code;
        self.word >= first && (self.word <= last || self.code_after)
    }

    /// Divide text into parts that are code and that are not.
    fn text<'t>(&mut self, text: &'t str) -> Vec<(&'t str, bool)> {
        let mut parts = Vec::new();
        let mut start = 0;
        let mut code = None;
        for (at, c) in text.char_indices() {
            if c.is_ascii_whitespace() {
                self.space();
                continue;
            }
            let now = self.content();
            if let Some(before) = code.replace(now)
                && before != now
            {
                parts.push((&text[start..at], before));
                start = at;
            }
        }
        parts.push((&text[start..], code.unwrap_or(false)));
        parts
    }
}

fn trim_line_break(s: &str) -> &str {
    s.strip_suffix('\n').unwrap_or(s)
}

/// Whether a command in the same kind of text as `format`, such as `@code`, is code.
fn is_code_format(format: &str) -> bool {
    let name = format.trim().trim_start_matches('@').trim_end_matches("{}");
    crate::Style::from_name(name).is_some_and(crate::Style::is_code)
}

/// Add what must start a line and takes all of it.
fn push_line(inlines: &mut Vec<Inline>, line: Inline) {
    let at_line_start = matches!(
        inlines.last(),
        None | Some(
            Inline::SoftBreak { .. }
                | Inline::Directive { .. }
                | Inline::Conditional { .. }
                | Inline::TextLine { .. }
        )
    );
    if !at_line_start {
        inlines.push(Inline::SoftBreak { span: Span::NONE });
    }
    inlines.push(line);
}

/// Make one paragraph of the first one from `start` on and the last one before, if there are
/// only conditionals between them.
fn join_paragraphs(blocks: &mut Vec<Block>, start: usize) {
    let is_mark = |block: &Block| matches!(block, Block::Conditional { .. });
    let Some(next) = (start..blocks.len()).find(|&n| !is_mark(&blocks[n])) else {
        return;
    };
    let Some(last) = blocks[..start].iter().rposition(|b| !is_mark(b)) else {
        return;
    };
    if !matches!(blocks[next], Block::Paragraph { .. }) {
        return;
    }
    let (before, after) = blocks.split_at_mut(last + 1);
    let Some(Block::Paragraph { inlines, .. }) = before.last_mut() else {
        return;
    };
    for block in &mut after[..next - last] {
        match block {
            Block::Conditional {
                command, argument, ..
            } => {
                let mark = Inline::Conditional {
                    command: *command,
                    argument: argument.take(),
                    span: Span::NONE,
                };
                push_line(inlines, mark);
            }
            Block::Paragraph { inlines: more, .. } => inlines.append(more),
            _ => {}
        }
    }
    blocks.drain(last + 1..=next);
}
