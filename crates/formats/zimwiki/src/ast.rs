//! ZimWiki AST.
//!
//! Every node's span is a byte range of the original input covering the whole
//! construct, delimiters and indentation included, but not the line
//! terminator that ends it.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// A parsed ZimWiki page.
#[derive(Debug, Clone, Default)]
pub struct ZimwikiDoc {
    /// The `Name: value` lines Zim writes at the top of a page file. Only
    /// recognized when the first is `Content-Type: text/x-zim-wiki`.
    pub headers: Vec<Header>,
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl ZimwikiDoc {
    pub fn strip_spans(mut self) -> Self {
        self.span = Span::NONE;
        for header in &mut self.headers {
            header.span = Span::NONE;
        }
        let mut pending: Vec<&mut Block> = self.blocks.iter_mut().collect();
        while let Some(block) = pending.pop() {
            block.strip_shallow(&mut pending);
        }
        self
    }
}

/// One page header. Continuation lines are joined to `value` with `\n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
    pub span: Span,
}

/// Block-level element. `indent` counts tabs; four spaces count as one tab.
#[derive(Debug, Clone)]
pub enum Block {
    Paragraph {
        indent: usize,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// `level` is 1 (`======`) to 5 (`==`).
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        span: Span,
    },
    /// A `'''` block. `content` has the block's indentation and its last line
    /// terminator removed. If it has only blank lines, it keeps that too: the
    /// block without lines is `""`, the one with a blank line `"\n"`.
    CodeBlock {
        indent: usize,
        content: String,
        span: Span,
    },
    /// A `{{{type: params` ... `}}}` block, which Zim hands to the plugin
    /// registered for `object_type`.
    Object {
        indent: usize,
        object_type: String,
        /// Everything after the colon on the opening line, trimmed. See
        /// [`object_attributes`].
        params: String,
        /// Same conventions as [`Block::CodeBlock`]'s content.
        content: String,
        span: Span,
    },
    List {
        ordered: bool,
        /// Indentation of a top-level list. 0 for a nested list, whose
        /// indentation follows from its depth.
        indent: usize,
        items: Vec<ListItem>,
        span: Span,
    },
    /// The first row is the header row; its cells hold no markup.
    Table {
        columns: Vec<Column>,
        rows: Vec<TableRow>,
        span: Span,
    },
    HorizontalRule {
        span: Span,
    },
}

impl Block {
    pub fn strip_spans(mut self) -> Self {
        let mut pending = vec![&mut self];
        while let Some(block) = pending.pop() {
            block.strip_shallow(&mut pending);
        }
        self
    }

    /// Clears the spans of everything but nested blocks, which are queued.
    fn strip_shallow<'a>(&'a mut self, pending: &mut Vec<&'a mut Block>) {
        match self {
            Block::Paragraph { inlines, span, .. } | Block::Heading { inlines, span, .. } => {
                *span = Span::NONE;
                clear_inline_spans(inlines);
            }
            Block::CodeBlock { span, .. }
            | Block::Object { span, .. }
            | Block::HorizontalRule { span } => *span = Span::NONE,
            Block::List { items, span, .. } => {
                *span = Span::NONE;
                for item in items {
                    item.span = Span::NONE;
                    pending.extend(item.children.iter_mut());
                }
            }
            Block::Table { rows, span, .. } => {
                *span = Span::NONE;
                for row in rows {
                    row.span = Span::NONE;
                    for cell in &mut row.cells {
                        cell.span = Span::NONE;
                        clear_inline_spans(&mut cell.inlines);
                    }
                }
            }
        }
    }
}

/// A list item. The parser puts the item's text in a leading
/// [`Block::Paragraph`] (absent when the item is empty), followed by any
/// nested lists.
#[derive(Debug, Clone)]
pub struct ListItem {
    pub marker: Marker,
    pub children: Vec<Block>,
    pub span: Span,
}

/// Nested lists are dropped from a worklist: their depth is bounded only by
/// the input size, so the derived recursive drop could overflow the stack.
impl Drop for ListItem {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(mut block) = pending.pop() {
            if let Block::List { items, .. } = &mut block {
                for item in items {
                    pending.append(&mut item.children);
                }
            }
        }
    }
}

/// How a list item is marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    /// `*`
    Bullet,
    /// `•`, which Zim reads as `*`.
    UnicodeBullet,
    Checkbox(Checkbox),
    /// The number or single letter before the `.`, as written.
    Number(String),
}

impl Marker {
    pub fn is_ordered(&self) -> bool {
        matches!(self, Marker::Number(_))
    }
}

/// Checkbox states, by Zim's names for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkbox {
    /// `[ ]`
    Unchecked,
    /// `[*]`
    Checked,
    /// `[x]`
    XChecked,
    /// `[>]`
    Migrated,
    /// `[<]`
    Transmigrated,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Column {
    pub align: Align,
    /// Set by a `<` at the end of the header cell: long text wraps.
    pub wrap: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    /// `---`
    #[default]
    Normal,
    /// `:--`
    Left,
    /// `--:`
    Right,
    /// `:-:`
    Center,
}

#[derive(Debug, Clone)]
pub struct TableRow {
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A table cell. Its span starts at the pipe before it.
#[derive(Debug, Clone)]
pub struct TableCell {
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// Inline element. Inline markup never spans lines and never contains its own
/// kind; subscript and superscript don't contain each other, nor links other
/// links or images. See [`Writer`](crate::Writer) for how such trees are
/// written.
#[derive(Debug, Clone)]
pub enum Inline {
    Text(String, Span),
    Bold(Vec<Inline>, Span),
    Italic(Vec<Inline>, Span),
    /// `__text__`. Zim's code calls this "mark" and its manual "underline".
    Underline(Vec<Inline>, Span),
    Strikethrough(Vec<Inline>, Span),
    Subscript(Vec<Inline>, Span),
    Superscript(Vec<Inline>, Span),
    Code(String, Span),
    Link {
        url: String,
        /// The label. Empty when the link shows its target.
        children: Vec<Inline>,
        /// A bare URL or email address in the text, without `[[ ]]`.
        autolink: bool,
        span: Span,
    },
    Image {
        url: String,
        /// Zim's display options, undecoded (`width=100&href=Page`). A query
        /// string that isn't one of Zim's options stays in `url`.
        options: Option<String>,
        alt: Option<String>,
        span: Span,
    },
    /// `{{id: name}}`
    Anchor {
        name: String,
        span: Span,
    },
    /// `@name`; `name` excludes the `@`.
    Tag {
        name: String,
        span: Span,
    },
    /// A newline inside a paragraph, which Zim shows as one, or `\n` in a
    /// table cell.
    LineBreak {
        span: Span,
    },
}

impl Inline {
    pub fn strip_spans(mut self) -> Self {
        clear_inline_spans(std::slice::from_mut(&mut self));
        self
    }
}

fn clear_inline_spans(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Bold(children, span)
            | Inline::Italic(children, span)
            | Inline::Underline(children, span)
            | Inline::Strikethrough(children, span)
            | Inline::Subscript(children, span)
            | Inline::Superscript(children, span)
            | Inline::Link { children, span, .. } => {
                *span = Span::NONE;
                clear_inline_spans(children);
            }
            Inline::Text(_, span)
            | Inline::Code(_, span)
            | Inline::Image { span, .. }
            | Inline::Anchor { span, .. }
            | Inline::Tag { span, .. }
            | Inline::LineBreak { span } => *span = Span::NONE,
        }
    }
}

/// Reads the `name=value` and `name="quoted ""value"""` pairs of an object's
/// `params`. Names are lowercased, as Zim does. Other text is skipped.
pub fn object_attributes(params: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut rest = params;
    while let Some(eq) = rest.find('=') {
        let before = &rest[..eq];
        let name_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .last()
            .map_or(eq, |(i, _)| i);
        let name = before[name_start..].to_lowercase();
        rest = &rest[eq + 1..];
        if name.is_empty() {
            continue;
        }
        let quoted = rest.strip_prefix('"').and_then(|body| {
            let mut value = String::new();
            let mut chars = body.char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if c != '"' {
                    value.push(c);
                } else if chars.next_if(|&(_, next)| next == '"').is_some() {
                    value.push('"');
                } else {
                    return Some((value, &body[i + 1..]));
                }
            }
            None
        });
        let (value, after) = quoted.unwrap_or_else(|| {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (rest[..end].to_string(), &rest[end..])
        });
        attributes.push((name, value));
        rest = after;
    }
    attributes
}
