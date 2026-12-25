use std::borrow::Cow;
use std::cell::Cell;

use super::*;
use crate::{
    Accent, ArgCommand, Conditional, Environment, HeadingKind, ListItem, NoteCommand, RawCommand,
    RawInlineCommand, Style, SymbolKind,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Properties,
    Severity, WarningKind,
};
use rescribe_std::{node, prop};

/// Parse Texinfo into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse Texinfo with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (doc, diagnostics) = crate::parse(input);
    let mut reader = Reader::new(false);
    for d in diagnostics {
        let kind = WarningKind::Simplified(d.code.to_string());
        let at = format!("{} at byte {}", d.message, d.span.start);
        let warning = FidelityWarning::new(Severity::Minor, kind, at);
        reader.warnings.push(warning);
    }
    let mut metadata = Properties::new();
    let content = Node::new(node::DOCUMENT).children(reader.document(&doc.blocks, &mut metadata));
    let document = Document {
        content,
        resources: Default::default(),
        metadata,
        source: None,
    };
    Ok(ConversionResult::with_warnings(document, reader.warnings))
}

/// A block, or part of a paragraph that a conditional divides.
struct Piece<'a> {
    block: Cow<'a, Block>,
    /// Goes on with the paragraph before.
    joined: bool,
}

pub(super) struct Reader {
    warnings: Vec<FidelityWarning>,
    /// Lost markup has been reported.
    warned_of_markup: bool,
    /// Reading code, in which dashes and quotation marks stand for themselves.
    code: bool,
}

impl Reader {
    pub(super) fn new(code: bool) -> Self {
        Reader {
            warnings: Vec::new(),
            warned_of_markup: false,
            code,
        }
    }

    /// Translate the top level, where some blocks describe the document rather than being content.
    fn document(&mut self, blocks: &[Block], metadata: &mut Properties) -> Vec<Node> {
        let mut content = Vec::new();
        let mut trailer = String::new();
        let mut has_title = false;
        for block in blocks {
            match block {
                Block::TextLine {
                    command, inlines, ..
                } if command == "settitle" && !has_title => {
                    has_title = true;
                    metadata.set(prop::TITLE, self.flat(inlines, false).trim());
                    if !is_plain(inlines) {
                        metadata.set(TITLE_SOURCE, inline_source(inlines));
                    }
                }
                Block::Directive { name, argument, .. } if name == "\\input" => {
                    metadata.set(INPUT, argument.as_str());
                }
                Block::Directive { name, argument, .. } if name.is_empty() => {
                    trailer.push_str(argument);
                    trailer.push('\n');
                }
                // The writer always ends the document.
                Block::Directive { name, argument, .. } if name == "bye" && argument.is_empty() => {
                }
                _ => content.push(block),
            }
        }
        if !trailer.is_empty() {
            metadata.set(TRAILER, trailer);
        }
        self.blocks(content)
    }

    pub(super) fn blocks<'a>(&mut self, blocks: impl IntoIterator<Item = &'a Block>) -> Vec<Node> {
        let mut pieces = Vec::new();
        for block in blocks {
            divide(block, &mut pieces);
        }
        let partners = partners(pieces.iter().map(|piece| conditional_mark(&piece.block)));
        self.pieces(&pieces, &partners, 0)
    }

    /// Translate pieces. `partners` has the index of each conditional's `@end`, which like that
    /// of the pieces counts from `offset`.
    fn pieces(&mut self, pieces: &[Piece], partners: &[Option<usize>], offset: usize) -> Vec<Node> {
        let mut nodes = Vec::new();
        let mut node_line: Option<&Block> = None;
        let mut at = 0;
        while at < pieces.len() {
            let Piece { block, joined } = &pieces[at];
            if let Some(line @ Block::Directive { argument, .. }) = node_line.take() {
                if matches!(**block, Block::Heading { .. }) {
                    nodes.push(self.block(block).prop(NODE, argument.as_str()));
                    at += 1;
                    continue;
                }
                nodes.push(raw_block(line));
            }
            match &**block {
                Block::Directive { name, .. } if name == "node" => node_line = Some(block),
                Block::Conditional {
                    command, argument, ..
                } => match partners[at] {
                    Some(end) => {
                        let inner = at + 1..end - offset;
                        nodes.push(self.conditional(
                            *command,
                            argument.as_deref().unwrap_or(""),
                            &pieces[inner.clone()],
                            &partners[inner.clone()],
                            offset + inner.start,
                        ));
                        at = inner.end;
                    }
                    None => {
                        self.warn_loose_conditional(*command);
                        nodes.push(raw_block(block));
                    }
                },
                block => {
                    let node = self.block(block);
                    nodes.push(if *joined {
                        node.prop(JOINED, true)
                    } else {
                        node
                    });
                }
            }
            at += 1;
        }
        nodes.extend(node_line.map(raw_block));
        nodes
    }

    fn conditional(
        &mut self,
        command: Conditional,
        argument: &str,
        pieces: &[Piece],
        partners: &[Option<usize>],
        offset: usize,
    ) -> Node {
        if !command.is_single_format() || !argument.is_empty() {
            return conditional_node(Node::new(node::DIV), command, argument)
                .children(self.pieces(pieces, partners, offset));
        }
        let mut blocks = Vec::new();
        for piece in pieces {
            let start = blocks.len();
            blocks.push(piece.block.clone().into_owned());
            if piece.joined {
                join_paragraphs(&mut blocks, start);
            }
        }
        let raw = Node::new(node::RAW_BLOCK)
            .prop(prop::FORMAT, command.name())
            .prop(prop::CONTENT, trim_line_break(&blocks_source(blocks)));
        let first = pieces
            .iter()
            .find(|piece| conditional_mark(&piece.block).is_none());
        if first.is_some_and(|piece| piece.joined) {
            raw.prop(JOINED, true)
        } else {
            raw
        }
    }

    fn warn_loose_conditional(&mut self, command: Conditional) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::Simplified(command.name().to_string()),
            "conditional across the boundaries of an item or block; its contents count as if \
             unconditional",
        ));
    }

    fn block(&mut self, block: &Block) -> Node {
        match block {
            Block::Heading {
                level,
                kind,
                inlines,
                ..
            } => {
                let heading = Node::new(node::HEADING)
                    .prop(prop::LEVEL, i64::from((*level).max(1)))
                    .children(self.inlines(inlines));
                if *kind == HeadingKind::Numbered {
                    heading
                } else {
                    heading.prop(COMMAND, kind.command(*level))
                }
            }
            Block::Paragraph { inlines, .. } => match inlines.as_slice() {
                [caption @ Inline::Note { command, .. }] if *command != NoteCommand::Footnote => {
                    self.inline(caption)
                }
                _ => Node::new(node::PARAGRAPH).children(self.inlines(inlines)),
            },
            Block::Preformatted { inlines, .. } => {
                let text = self.flat(inlines, self.code);
                Node::new(node::CODE_BLOCK)
                    .prop(prop::CONTENT, trim_line_break(&text))
                    .prop(SOURCE, block_source(block))
            }
            Block::Environment {
                command,
                argument,
                children,
                ..
            } => self.environment(block, *command, argument, children),
            Block::List {
                ordered,
                marker,
                lead,
                items,
                ..
            } => {
                let mut list = Node::new(node::LIST).prop(prop::ORDERED, *ordered);
                if let Some(marker) = marker {
                    list = list.prop(ARGUMENT, marker.as_str());
                    if *ordered {
                        list = numbering(list, marker);
                    }
                }
                self.with_lead(list, lead).children(items.iter().map(
                    |ListItem { children, .. }| {
                        Node::new(node::LIST_ITEM).children(self.compact_blocks(children))
                    },
                ))
            }
            Block::DefinitionList {
                command,
                format,
                lead,
                items,
                ..
            } => {
                let mut list = Node::new(node::DEFINITION_LIST)
                    .prop(COMMAND, command.name())
                    .prop(ARGUMENT, format.as_str());
                list = self.with_lead(list, lead);
                for item in items {
                    for term in &item.terms {
                        let code = is_code_format(format);
                        let mut node = Node::new(node::DEFINITION_TERM)
                            .children(self.with_code(code, |r| r.inlines(&term.inlines)));
                        if term.itemx {
                            node = node.prop("texinfo:itemx", true);
                        }
                        if !term.before.is_empty() {
                            self.warn_loose_conditionals(&term.before);
                            node = node.prop(BEFORE, blocks_source(term.before.clone()));
                        }
                        list = list.child(node);
                    }
                    let description = self.blocks(&item.children);
                    list = list.child(Node::new(node::DEFINITION_DESC).children(description));
                }
                list
            }
            Block::Table {
                columns,
                lead,
                rows,
                ..
            } => {
                let table = Node::new(node::TABLE).prop(ARGUMENT, columns.as_str());
                self.with_lead(table, lead).children(rows.iter().map(|row| {
                    let kind = if row.is_header {
                        node::TABLE_HEADER
                    } else {
                        node::TABLE_CELL
                    };
                    let cells = row.cells.iter();
                    Node::new(node::TABLE_ROW).children(
                        cells.map(|cell| {
                            Node::new(kind).children(self.compact_blocks(&cell.children))
                        }),
                    )
                }))
            }
            Block::MenuEntry { .. } => Node::new("menu")
                .children(self.menu_entry(block))
                .prop(SOURCE, block_source(block)),
            Block::RawBlock {
                command, content, ..
            } => match command {
                RawCommand::Verbatim => Node::new(node::CODE_BLOCK)
                    .prop(prop::CONTENT, trim_line_break(content))
                    .prop(COMMAND, command.name()),
                RawCommand::DisplayMath => {
                    let node = Node::new("math_display");
                    let source = || block_source(block);
                    self.with_raw(node, MATH_SOURCE, trim_line_break(content), source)
                }
                RawCommand::Tex
                | RawCommand::Html
                | RawCommand::Latex
                | RawCommand::Docbook
                | RawCommand::Xml => {
                    let node = Node::new(node::RAW_BLOCK).prop(prop::FORMAT, command.name());
                    let source = || block_source(block);
                    self.with_raw(node, prop::CONTENT, trim_line_break(content), source)
                }
                RawCommand::Ignore
                | RawCommand::Macro
                | RawCommand::RMacro
                | RawCommand::LineMacro => raw_block(block),
            },
            Block::Directive { name, .. } if name == "noindent" || name == "indent" => {
                Node::new(name.as_str())
            }
            Block::TextLine {
                command, inlines, ..
            } if !command.ends_with("index")
                && !matches!(command.as_str(), "settitle" | "nodedescription") =>
            {
                let line = Node::new(node::PARAGRAPH)
                    .prop(COMMAND, command.as_str())
                    .children(self.inlines(inlines));
                if command == "center" {
                    line.prop("style:align", "center")
                } else {
                    line
                }
            }
            Block::Conditional { command, .. } => {
                self.warn_loose_conditional(*command);
                raw_block(block)
            }
            Block::Directive { .. } | Block::TextLine { .. } => raw_block(block),
        }
    }

    fn environment(
        &mut self,
        block: &Block,
        command: Environment,
        argument: &[Inline],
        children: &[Block],
    ) -> Node {
        if matches!(
            command,
            Environment::DocumentDescription | Environment::NodeDescriptionBlock
        ) {
            // About the document rather than in it.
            return raw_block(block);
        }
        let mut node = Node::new(if command.is_quotation() {
            node::BLOCKQUOTE
        } else if command == Environment::Float {
            "float"
        } else {
            node::DIV
        })
        .prop(COMMAND, command.name());
        if command.is_menu() {
            node.kind = "menu".into();
            if !argument.is_empty() {
                node = node.prop(ARGUMENT, inline_source(argument));
            }
            let (children, blank) = self.menu(children);
            if !blank.is_empty() {
                node = node.prop(TRAILER, blank);
            }
            return node.children(children);
        }
        if command.is_preformatted() {
            node.kind = node::CODE_BLOCK.into();
            return self.preformatted(node, block, command, argument, children);
        }
        if command.is_definition() || command == Environment::DefBlock {
            node.kind = node::DEFINITION_LIST.into();
            let mut children = children;
            if !argument.is_empty() {
                let term = Node::new(node::DEFINITION_TERM);
                node = node.child(term.children(self.definition_line(command.name(), argument)));
            }
            while let [
                Block::TextLine {
                    command, inlines, ..
                },
                rest @ ..,
            ] = children
                && command.starts_with("def")
            {
                let term = Node::new(node::DEFINITION_TERM).prop(COMMAND, command.as_str());
                node = node.child(term.children(self.definition_line(command, inlines)));
                children = rest;
            }
            return node.child(Node::new(node::DEFINITION_DESC).children(self.blocks(children)));
        }
        if !argument.is_empty() {
            node = node.prop(ARGUMENT, inline_source(argument));
        }
        if command == Environment::Float {
            let (kind, label) = float_argument(argument);
            for (name, value) in [(FLOAT_TYPE, kind), (prop::LABEL, label)] {
                if !value.is_empty() {
                    node = node.prop(name, value);
                }
            }
        }
        node.children(self.blocks(children))
    }

    fn preformatted(
        &mut self,
        mut node: Node,
        block: &Block,
        command: Environment,
        argument: &[Inline],
        children: &[Block],
    ) -> Node {
        let code = is_code_block(command);
        let plain = argument.is_empty()
            && match children {
                [] => true,
                [Block::Preformatted { inlines, .. }] => is_plain(inlines),
                _ => false,
            };
        let mut text = Flat::default();
        for child in children {
            text.block(child, code);
        }
        self.warn_of_hidden(text.hidden);
        node = node.prop(prop::CONTENT, trim_line_break(&text.text));
        if matches!(command, Environment::Lisp | Environment::SmallLisp) {
            node = node.prop(prop::LANGUAGE, "lisp");
        } else if command == Environment::Example && !argument.is_empty() {
            let text = plain_text(argument, true);
            let language = text.split(',').next().unwrap_or("").trim();
            node = node.prop(prop::LANGUAGE, language.to_lowercase());
        }
        if plain {
            node
        } else {
            node.prop(SOURCE, block_source(block))
        }
    }

    fn menu_entry(&mut self, block: &Block) -> Vec<Node> {
        let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s.trim());
        match block {
            Block::MenuEntry {
                name,
                node,
                description,
                ..
            } => {
                let description = self.flat(description, false);
                let words: Vec<&str> = description.split_whitespace().collect();
                let mut term = Node::new(node::DEFINITION_TERM).child(text(node));
                if let Some(name) = name {
                    term = term.prop(ENTRY, name.as_str());
                }
                vec![
                    term,
                    Node::new(node::DEFINITION_DESC)
                        .child(Node::new(node::PARAGRAPH).child(text(&words.join(" ")))),
                ]
            }
            Block::Preformatted { inlines, .. } => {
                let comment = self.flat(inlines, false);
                vec![Node::new(node::PARAGRAPH).child(text(&comment))]
            }
            _ => vec![self.block(block)],
        }
    }

    /// Translate the words of a definition line, some of which are code.
    fn definition_line(&mut self, command: &str, inlines: &[Inline]) -> Vec<Node> {
        let mut words = DefinitionWords::new(command);
        let translate = |inline: &Inline| match inline {
            Inline::Text(text, _) => {
                let parts = words.text(text).into_iter();
                let text: String = parts.map(|(part, code)| characters(part, code)).collect();
                Node::new(node::TEXT).prop(prop::CONTENT, text)
            }
            Inline::Symbol(SymbolKind::Newline, _) | Inline::SoftBreak { .. } => {
                words.space();
                self.inline(inline)
            }
            _ => self.with_code(words.content(), |r| r.inline(inline)),
        };
        inlines.iter().map(translate).collect()
    }

    /// Translate the children of a menu. Returns also the source of the blank lines at its end.
    pub(super) fn menu(&mut self, children: &[Block]) -> (Vec<Node>, String) {
        let mut nodes = Vec::new();
        let mut blank = String::new();
        for child in children {
            let source = block_source(child);
            if matches!(child, Block::Preformatted { .. }) && source.trim().is_empty() {
                blank.push_str(&source);
                continue;
            }
            let before = std::mem::take(&mut blank);
            let mut entry = self.menu_entry(child).into_iter();
            if let Some(first) = entry.next() {
                nodes.push(match child {
                    Block::MenuEntry { .. } | Block::Preformatted { .. } => {
                        first.prop(SOURCE, before + &source)
                    }
                    _ if before.is_empty() => first,
                    _ => first.prop(BEFORE, before),
                });
            }
            nodes.extend(entry);
        }
        (nodes, blank)
    }

    /// Blocks of an item, cell or note; a lone paragraph is represented by its inlines.
    fn compact_blocks(&mut self, children: &[Block]) -> Vec<Node> {
        match children {
            [Block::Paragraph { inlines, .. }] if partial_marks(inlines).is_empty() => {
                self.inlines(inlines)
            }
            _ => self.blocks(children),
        }
    }

    /// Set a property to text in another language, given its form in Texinfo. The source is kept
    /// too, unless the writer would arrive at it anyway.
    fn with_raw(
        &mut self,
        node: Node,
        name: &str,
        content: &str,
        source: impl FnOnce() -> String,
    ) -> Node {
        let math = name == MATH_SOURCE;
        let decoded = if math {
            crate::raw::decode_math(content)
        } else {
            crate::raw::decode(content)
        };
        if let Some(text) = decoded {
            let encoded = if math {
                crate::raw::encode_math(&text)
            } else {
                crate::raw::encode(&text)
            };
            let node = node.prop(name, text);
            return if encoded == content {
                node
            } else {
                node.prop(SOURCE, source())
            };
        }
        self.warnings.push(FidelityWarning::new(
            Severity::Major,
            WarningKind::Simplified(node.kind.as_str().to_string()),
            "raw content has Texinfo commands, which were left as they are",
        ));
        node.prop(name, content).prop(SOURCE, source())
    }

    fn with_code<T>(&mut self, code: bool, read: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.code, code);
        let result = read(self);
        self.code = outer;
        result
    }

    // ── Inlines ──────────────────────────────────────────────────────────────

    pub(super) fn inlines(&mut self, inlines: &[Inline]) -> Vec<Node> {
        let partners = partners(inlines.iter().map(inline_mark));
        self.inline_range(inlines, &partners, 0)
    }

    fn inline_range(
        &mut self,
        inlines: &[Inline],
        partners: &[Option<usize>],
        offset: usize,
    ) -> Vec<Node> {
        let mut nodes = Vec::new();
        let mut at = 0;
        while at < inlines.len() {
            let Inline::Conditional {
                command, argument, ..
            } = &inlines[at]
            else {
                nodes.push(self.inline(&inlines[at]));
                at += 1;
                continue;
            };
            let Some(end) = partners[at] else {
                self.warn_loose_conditional(*command);
                nodes.push(raw_inline("texinfo", inline_source(&inlines[at..=at])));
                at += 1;
                continue;
            };
            let argument = argument.as_deref().unwrap_or("");
            let inner = at + 1..end - offset;
            let children = &inlines[inner.clone()];
            nodes.push(if command.is_single_format() && argument.is_empty() {
                raw_inline(command.name(), inline_source(children))
            } else {
                let marks = &partners[inner.clone()];
                conditional_node(Node::new(node::SPAN), *command, argument)
                    .children(self.inline_range(children, marks, offset + inner.start))
            });
            at = inner.end + 1;
        }
        nodes
    }

    fn inline(&mut self, inline: &Inline) -> Node {
        let source = || inline_source(std::slice::from_ref(inline));
        let text = |s: &str| Node::new(node::TEXT).prop(prop::CONTENT, s);
        match inline {
            Inline::Text(s, _) => text(&characters(s, self.code)),
            Inline::Styled {
                style: Style::Hyphenation | Style::ErrorMessage,
                ..
            } => raw_inline("texinfo", source()),
            Inline::Styled {
                style, children, ..
            } => {
                let code = code_within(*style, self.code);
                if let Some((_, kind)) = TEXT_STYLES.iter().find(|(s, _)| s == style) {
                    let node = Node::new(*kind).prop(prop::CONTENT, self.flat(children, code));
                    return if is_plain(children) {
                        node
                    } else {
                        node.prop(SOURCE, source())
                    };
                }
                let node = match CONTAINER_STYLES.iter().find(|(s, _)| s == style) {
                    Some((_, kind)) => Node::new(*kind),
                    None => Node::new(node::SPAN).prop(COMMAND, style.name()),
                };
                node.children(self.with_code(code, |r| r.inlines(children)))
            }
            Inline::Note {
                command, children, ..
            } => {
                let node = match command {
                    NoteCommand::Footnote => Node::new(node::FOOTNOTE_DEF),
                    NoteCommand::Caption => Node::new(node::CAPTION),
                    NoteCommand::ShortCaption => {
                        Node::new(node::CAPTION).prop(COMMAND, command.name())
                    }
                };
                node.children(self.with_code(false, |r| r.compact_blocks(children)))
            }
            Inline::Command { command, args, .. } => self.command(*command, args, source),
            Inline::Accent { .. } => {
                text(&plain_text(std::slice::from_ref(inline), self.code)).prop(SOURCE, source())
            }
            Inline::Symbol(kind, _) => Node::new("symbol")
                .prop("symbol", kind.name())
                .prop(prop::CONTENT, kind.text()),
            Inline::Verb { content, .. } => Node::new(node::CODE)
                .prop(prop::CONTENT, content.as_str())
                .prop(SOURCE, source()),
            Inline::Raw {
                command: RawInlineCommand::Math,
                content,
                ..
            } => self.with_raw(Node::new("math_inline"), MATH_SOURCE, content, source),
            Inline::Raw {
                command: RawInlineCommand::InlineRaw,
                content,
                ..
            } => match content.split_once(',') {
                Some((format, content)) => {
                    let node = Node::new(node::RAW_INLINE).prop(prop::FORMAT, format.trim());
                    self.with_raw(node, prop::CONTENT, content.trim_start(), source)
                }
                None => raw_inline("texinfo", source()),
            },
            Inline::Group { children, .. } => Node::new(node::SPAN)
                .prop(COMMAND, GROUP)
                .children(self.inlines(children)),
            Inline::Unknown {
                name,
                children: Some(children),
                ..
            } => Node::new(node::SPAN)
                .prop(COMMAND, name.as_str())
                .children(self.inlines(children)),
            Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
            Inline::SoftBreak { .. } => Node::new(node::SOFT_BREAK),
            Inline::Unknown { .. }
            | Inline::Directive { .. }
            | Inline::Conditional { .. }
            | Inline::TextLine { .. } => raw_inline("texinfo", source()),
        }
    }

    fn command(
        &mut self,
        command: ArgCommand,
        args: &[Vec<Inline>],
        source: impl Fn() -> String,
    ) -> Node {
        use ArgCommand::*;
        if matches!(command, Uref | Url) {
            return self.link(command, args);
        }
        let hidden = Cell::new(Hidden::default());
        let arg = |n: usize, code: bool| {
            let mut flat = Flat {
                hidden: hidden.take(),
                ..Flat::default()
            };
            flat.inlines(args.get(n)?, code);
            hidden.set(flat.hidden);
            Some(flat.text.trim().to_string()).filter(|s| !s.is_empty())
        };
        // Names, addresses and the like are not running text.
        let first = arg(0, true).unwrap_or_default();
        let with = |mut node: Node, props: &[(&str, Option<String>)]| {
            for (name, value) in props {
                if let Some(value) = value {
                    node = node.prop(*name, value.as_str());
                }
            }
            node
        };
        let node = match command {
            Uref | Url | Value | InlineFmt | InlineFmtIfElse | InlineIfClear | InlineIfSet => {
                return raw_inline("texinfo", source());
            }
            Email => with(
                Node::new("email")
                    .prop(ADDRESS, first)
                    .prop(SOURCE, source()),
                &[(prop::CONTENT, arg(1, self.code))],
            ),
            Xref | Ref | Pxref | InfoRef | Link => {
                let node = Node::new("cross_ref")
                    .prop(COMMAND, command.name())
                    .prop(NODE, first)
                    .prop(SOURCE, source());
                let entry = arg(1, self.code);
                if matches!(command, InfoRef | Link) {
                    with(node, &[(prop::CONTENT, entry), (MANUAL, arg(2, true))])
                } else {
                    // The title is for people to read; the entry name is mostly for Info.
                    let props = [
                        (prop::CONTENT, arg(2, self.code).or_else(|| entry.clone())),
                        (ENTRY, entry),
                        (MANUAL, arg(3, true)),
                        (PRINTED_MANUAL, arg(4, self.code)),
                    ];
                    with(node, &props)
                }
            }
            Image => {
                let url = match arg(4, true) {
                    Some(extension) if extension.starts_with('.') => first + &extension,
                    Some(extension) => format!("{first}.{extension}"),
                    None => first,
                };
                let props = [
                    ("width", arg(1, true)),
                    ("height", arg(2, true)),
                    (prop::ALT, arg(3, false)),
                ];
                let node = Node::new(node::IMAGE).prop(prop::URL, url);
                with(node.prop(SOURCE, source()), &props)
            }
            Abbr | Acronym => with(
                Node::new(command.name()).prop(SOURCE, source()),
                &[
                    (prop::CONTENT, arg(0, self.code)),
                    (EXPANSION, arg(1, self.code)),
                ],
            ),
            Anchor | NamedAnchor => {
                let node = Node::new("anchor").prop(prop::ID, first);
                if command == Anchor && args.iter().all(|a| is_plain(a)) {
                    node
                } else {
                    node.prop(SOURCE, source())
                }
            }
            Unicode => Node::new(node::TEXT)
                .prop(prop::CONTENT, unicode_text(&first))
                .prop(SOURCE, source()),
        };
        self.warn_of_hidden(hidden.take());
        node
    }

    fn link(&mut self, command: ArgCommand, args: &[Vec<Inline>]) -> Node {
        let arg = |n: usize| args.get(n).map_or(&[][..], Vec::as_slice);
        let url = self.flat(arg(0), true).trim().to_string();
        let mut link = Node::new(node::LINK).prop(prop::URL, url.as_str());
        if command == ArgCommand::Url {
            link = link.prop(COMMAND, command.name());
        }
        if !is_plain(arg(0)) {
            link = link.prop(URL_SOURCE, inline_source(arg(0)));
        }
        // The third argument is text to use without the URL.
        if !is_blank(arg(2)) {
            return link
                .prop(REPLACED_TEXT, inline_source(arg(1)))
                .children(self.inlines(arg(2)));
        }
        if !is_blank(arg(1)) {
            return link.children(self.inlines(arg(1)));
        }
        link.child(Node::new(node::TEXT).prop(prop::CONTENT, url))
    }

    // ── Text without structure ───────────────────────────────────────────────

    /// The text of `inlines`, with a warning about what it does not show.
    fn flat(&mut self, inlines: &[Inline], code: bool) -> String {
        let mut flat = Flat::default();
        flat.inlines(inlines, code);
        self.warn_of_hidden(flat.hidden);
        flat.text
    }

    fn warn_of_hidden(&mut self, hidden: Hidden) {
        let mut warn = |lost: bool, what: &str, message: &str| {
            if lost {
                let kind = WarningKind::FeatureLost(what.to_string());
                let warning = FidelityWarning::new(Severity::Major, kind, message);
                self.warnings.push(warning);
            }
        };
        warn(
            hidden.note,
            "footnote",
            "note in text that has no structure, such as code; only its source is kept",
        );
        warn(
            hidden.conditional,
            "conditional",
            "conditionals in text that has no structure, such as code; the text has the contents \
             of all of them",
        );
        warn(
            hidden.raw,
            "raw",
            "raw content or a macro in text that has no structure, such as code; only its source \
             is kept",
        );
        if hidden.markup && !self.warned_of_markup {
            self.warned_of_markup = true;
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::Simplified("markup".to_string()),
                "markup in text that has no structure, such as code; only its source is kept",
            ));
        }
    }

    /// Keep the source of what precedes the first item.
    fn with_lead(&mut self, node: Node, lead: &[Block]) -> Node {
        if lead.is_empty() {
            return node;
        }
        self.warn_loose_conditionals(lead);
        let is_content = |block: &Block| match block {
            Block::Directive { .. } | Block::Conditional { .. } => false,
            Block::TextLine { command, .. } => !command.ends_with("index"),
            _ => true,
        };
        if lead.iter().any(is_content) {
            self.warnings.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::FeatureLost("text before the first item".to_string()),
                "content of a list or table before its first item; only its source is kept",
            ));
        }
        node.prop(LEAD, blocks_source(lead.to_vec()))
    }

    fn warn_loose_conditionals(&mut self, blocks: &[Block]) {
        for block in blocks {
            if let Block::Conditional { command, .. } = block {
                self.warn_loose_conditional(*command);
            }
        }
    }
}

// ── Conditionals ─────────────────────────────────────────────────────────────

/// Whether a line of a conditional begins it; `None` for anything else.
fn conditional_mark(block: &Block) -> Option<bool> {
    match block {
        Block::Conditional { argument, .. } => Some(argument.is_some()),
        _ => None,
    }
}

fn inline_mark(inline: &Inline) -> Option<bool> {
    match inline {
        Inline::Conditional { argument, .. } => Some(argument.is_some()),
        _ => None,
    }
}

/// For each line that begins a conditional, the index of the one that ends it. The parser takes
/// an `@end` for one only if it goes with the last that is open.
fn partners(marks: impl Iterator<Item = Option<bool>>) -> Vec<Option<usize>> {
    let mut partners = Vec::new();
    let mut open = Vec::new();
    for (at, mark) in marks.enumerate() {
        partners.push(None);
        match mark {
            Some(true) => open.push(at),
            Some(false) => {
                if let Some(start) = open.pop() {
                    partners[start] = Some(at);
                }
            }
            None => {}
        }
    }
    partners
}

/// Where a paragraph has one line of a conditional but not the other.
fn partial_marks(inlines: &[Inline]) -> Vec<usize> {
    let mut open = Vec::new();
    let mut partial = Vec::new();
    for (at, inline) in inlines.iter().enumerate() {
        match inline_mark(inline) {
            Some(true) => open.push(at),
            Some(false) if open.pop().is_none() => partial.push(at),
            _ => {}
        }
    }
    partial.append(&mut open);
    partial
}

/// Divide a paragraph at the lines of conditionals that only begin or end in it, so that they
/// stand beside the ones they go with.
fn divide<'a>(block: &'a Block, pieces: &mut Vec<Piece<'a>>) {
    let whole = Piece {
        block: Cow::Borrowed(block),
        joined: false,
    };
    let Block::Paragraph { inlines, span } = block else {
        return pieces.push(whole);
    };
    let marks = partial_marks(inlines);
    if marks.is_empty() {
        return pieces.push(whole);
    }
    let mut joined = false;
    let mut start = 0;
    for end in marks.into_iter().chain([inlines.len()]) {
        let text = match &inlines[start..end] {
            [text @ .., Inline::SoftBreak { .. }] => text,
            text => text,
        };
        if !text.is_empty() {
            pieces.push(Piece {
                block: Cow::Owned(Block::Paragraph {
                    inlines: text.to_vec(),
                    span: *span,
                }),
                joined,
            });
            joined = true;
        }
        if let Some(Inline::Conditional {
            command,
            argument,
            span,
        }) = inlines.get(end)
        {
            pieces.push(Piece {
                block: Cow::Owned(Block::Conditional {
                    command: *command,
                    argument: argument.clone(),
                    span: *span,
                }),
                joined: false,
            });
        }
        start = end + 1;
    }
}

fn conditional_node(node: Node, command: Conditional, argument: &str) -> Node {
    let node = node.prop(COMMAND, command.name());
    if argument.is_empty() {
        node
    } else {
        node.prop(ARGUMENT, argument)
    }
}

// ── Properties ───────────────────────────────────────────────────────────────

/// `@enumerate`'s argument is the first number or letter.
pub(super) fn numbering(list: Node, marker: &str) -> Node {
    if let Ok(start) = marker.parse::<i64>() {
        return list.prop(prop::START, start);
    }
    let letter = match marker.as_bytes() {
        [letter] if letter.is_ascii_alphabetic() => letter,
        _ => return list,
    };
    let (style, first) = if letter.is_ascii_lowercase() {
        ("lower-alpha", b'a')
    } else {
        ("upper-alpha", b'A')
    };
    list.prop(prop::LIST_STYLE, style)
        .prop(prop::START, i64::from(letter - first) + 1)
}

/// The type and label in the argument of `@float`.
pub(super) fn float_argument(argument: &[Inline]) -> (String, String) {
    let text = plain_text(argument, true);
    let (kind, label) = text.split_once(',').unwrap_or((&text, ""));
    (
        characters(kind.trim(), false).into_owned(),
        label.trim().to_string(),
    )
}

/// Whether the text of a preformatted block is code, rather than only laid out by the author.
pub(super) fn is_code_block(command: Environment) -> bool {
    use Environment::*;
    matches!(command, Example | SmallExample | Lisp | SmallLisp)
}

fn raw_block(block: &Block) -> Node {
    Node::new(node::RAW_BLOCK)
        .prop(prop::FORMAT, "texinfo")
        .prop(prop::CONTENT, block_source(block))
}

fn raw_inline(format: &str, content: String) -> Node {
    Node::new(node::RAW_INLINE)
        .prop(prop::FORMAT, format)
        .prop(prop::CONTENT, content)
}

fn block_source(block: &Block) -> String {
    blocks_source(vec![block.clone()])
}

// ── Text ─────────────────────────────────────────────────────────────────────

/// The characters that `text` stands for, given whether it is code.
fn characters(text: &str, code: bool) -> Cow<'_, str> {
    const CONVENTIONS: &[(&str, char)] = &[
        ("---", '\u{2014}'),
        ("--", '\u{2013}'),
        ("``", '\u{201c}'),
        ("''", '\u{201d}'),
        ("`", '\u{2018}'),
        ("'", '\u{2019}'),
    ];
    if code || !(text.contains(['`', '\'']) || text.contains("--")) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let convention = CONVENTIONS
            .iter()
            .find(|(ascii, _)| rest.starts_with(ascii));
        let (len, c) = convention.map_or((c.len_utf8(), c), |(ascii, c)| (ascii.len(), *c));
        out.push(c);
        rest = &rest[len..];
    }
    Cow::Owned(out)
}

/// Whether text in `style` is code, given whether it is where the style applies.
pub(super) fn code_within(style: Style, code: bool) -> bool {
    style.is_code() || (code && style != Style::Roman)
}

fn unicode_text(hex: &str) -> String {
    u32::from_str_radix(hex, 16)
        .ok()
        .and_then(char::from_u32)
        .map_or_else(|| format!("U+{hex}"), String::from)
}

fn is_plain(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| matches!(i, Inline::Text(..)))
}

/// Whether there is no text. Stops at the first that it finds.
fn is_blank(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::Text(text, _) => text.trim().is_empty(),
        Inline::Directive { .. } | Inline::SoftBreak { .. } => true,
        _ => false,
    })
}

pub(super) fn plain_text(inlines: &[Inline], code: bool) -> String {
    let mut flat = Flat::default();
    flat.inlines(inlines, code);
    flat.text
}

/// Text that has lost its structure.
#[derive(Default)]
struct Flat {
    text: String,
    hidden: Hidden,
}

/// What a [`Flat`] text does not show.
#[derive(Clone, Copy, Default)]
struct Hidden {
    note: bool,
    /// The text has what is inside, whatever the condition.
    conditional: bool,
    /// Macros, and text in another language.
    raw: bool,
    markup: bool,
}

impl Flat {
    fn line(&mut self, inlines: &[Inline], code: bool) {
        self.inlines(inlines, code);
        self.text.push('\n');
    }

    fn inlines(&mut self, inlines: &[Inline], code: bool) {
        for inline in inlines {
            self.inline(inline, code);
        }
    }

    fn inline(&mut self, inline: &Inline, code: bool) {
        match inline {
            Inline::Text(s, _) => self.text.push_str(&characters(s, code)),
            Inline::Styled {
                style, children, ..
            } => {
                self.hidden.markup = true;
                if !matches!(style, Style::Hyphenation | Style::ErrorMessage) {
                    self.inlines(children, code_within(*style, code));
                }
            }
            Inline::Note { .. } => self.hidden.note = true,
            Inline::Command { command, args, .. } => self.command(*command, args, code),
            Inline::Accent {
                accent, children, ..
            } => {
                let base = plain_text(children, code);
                match (accent.combining(), base.as_str()) {
                    (Some(mark), _) => {
                        let mut chars = base.chars();
                        self.text.extend(chars.next());
                        self.text.push(mark);
                        self.text.extend(chars);
                    }
                    (None, "i") if *accent == Accent::Dotless => self.text.push('\u{131}'),
                    (None, "j") if *accent == Accent::Dotless => self.text.push('\u{237}'),
                    (None, base) => self.text.push_str(base),
                }
            }
            Inline::Symbol(kind, _) => self.text.push_str(kind.text()),
            Inline::Verb { content, .. } => self.text.push_str(content),
            Inline::Raw {
                command: RawInlineCommand::Math,
                content,
                ..
            } => {
                self.hidden.markup = true;
                self.text.push_str(content);
            }
            Inline::Raw { .. } => self.hidden.raw = true,
            Inline::Group { children, .. } => self.inlines(children, code),
            Inline::Unknown { name, children, .. } => {
                self.hidden.raw = true;
                match children {
                    Some(children) => self.inlines(children, code),
                    None => {
                        self.text.push('@');
                        self.text.push_str(name);
                    }
                }
            }
            Inline::Conditional { .. } => self.hidden.conditional = true,
            Inline::Directive { .. } | Inline::TextLine { .. } => {}
            Inline::LineBreak { .. } => self.text.push('\n'),
            Inline::SoftBreak { .. } => self.text.push(' '),
        }
    }

    fn command(&mut self, command: ArgCommand, args: &[Vec<Inline>], code: bool) {
        use ArgCommand::*;
        let arg = |n: usize| args.get(n).map_or(&[][..], Vec::as_slice);
        // The text argument, or else the target.
        let shown = match command {
            Unicode => {
                let hex = plain_text(arg(0), true);
                self.text.push_str(&unicode_text(hex.trim()));
                return;
            }
            Anchor | NamedAnchor => {
                self.hidden.markup = true;
                return;
            }
            InlineFmt | InlineIfClear | InlineIfSet => {
                self.hidden.conditional = true;
                self.inlines(arg(1), code);
                return;
            }
            InlineFmtIfElse => {
                self.hidden.conditional = true;
                self.inlines(arg(1), code);
                self.inlines(arg(2), code);
                return;
            }
            Value => {
                self.hidden.raw = true;
                self.inlines(arg(0), true);
                return;
            }
            Abbr | Acronym => {
                self.hidden.markup = true;
                self.inlines(arg(0), code);
                return;
            }
            Uref | Url | Xref | Ref | Pxref => [2, 1].map(arg),
            Email | InfoRef | Link => [1, 1].map(arg),
            Image => [3, 3].map(arg),
        };
        self.hidden.markup = true;
        match shown.into_iter().find(|text| !is_blank(text)) {
            Some(text) => self.inlines(text, code),
            None => self.inlines(arg(0), true),
        }
    }

    /// Add the text a block contributes to a code block.
    fn block(&mut self, block: &Block, code: bool) {
        match block {
            Block::Preformatted { inlines, .. } => self.inlines(inlines, code),
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                self.line(inlines, code);
            }
            Block::TextLine {
                command, inlines, ..
            } => {
                if !command.ends_with("index") {
                    self.hidden.markup = true;
                    self.line(inlines, code);
                }
            }
            Block::Environment {
                command,
                argument,
                children,
                ..
            } => {
                // `@group` only affects where pages break.
                self.hidden.markup |= *command != Environment::Group;
                if command.is_definition() {
                    self.line(argument, code);
                }
                self.blocks(children, code);
            }
            Block::RawBlock {
                command, content, ..
            } => match command {
                RawCommand::Verbatim | RawCommand::DisplayMath => {
                    self.hidden.markup = true;
                    self.text.push_str(content);
                }
                RawCommand::Ignore => {}
                _ => self.hidden.raw = true,
            },
            Block::List { lead, items, .. } => {
                self.hidden.markup = true;
                self.blocks(lead, code);
                for item in items {
                    self.blocks(&item.children, code);
                }
            }
            Block::DefinitionList { lead, items, .. } => {
                self.hidden.markup = true;
                self.blocks(lead, code);
                for item in items {
                    for term in &item.terms {
                        self.blocks(&term.before, code);
                        self.line(&term.inlines, code);
                    }
                    self.blocks(&item.children, code);
                }
            }
            Block::Table { lead, rows, .. } => {
                self.hidden.markup = true;
                self.blocks(lead, code);
                for cell in rows.iter().flat_map(|row| &row.cells) {
                    self.blocks(&cell.children, code);
                }
            }
            Block::MenuEntry { node, .. } => {
                self.hidden.markup = true;
                self.text.push_str(node);
                self.text.push('\n');
            }
            Block::Conditional { .. } => self.hidden.conditional = true,
            Block::Directive { .. } => {}
        }
    }

    fn blocks(&mut self, blocks: &[Block], code: bool) {
        for block in blocks {
            self.block(block, code);
        }
    }
}
