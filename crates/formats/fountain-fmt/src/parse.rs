//! Fountain parser: text → AST.

use std::ops::Range;

use crate::ast::{Block, BlockKind, Diagnostic, FountainDoc, Inline, Severity, Span, TitleField};
use crate::block::{BlockParser, Element, Sink};
use crate::inline::{self, Piece};

/// Parse a Fountain string into a [`FountainDoc`].
///
/// All input is accepted. A note or boneyard without a closer is kept as text
/// and reported as a [`Diagnostic`].
pub fn parse(input: &str) -> (FountainDoc, Vec<Diagnostic>) {
    let mut parser = BlockParser::new();
    let mut builder = TreeBuilder {
        doc: FountainDoc {
            span: Span::new(0, input.len()),
            ..FountainDoc::default()
        },
        ..TreeBuilder::default()
    };
    while parser.step(input, true, &mut builder) {}
    (builder.doc, builder.diagnostics)
}

/// The value of a title field, in the form documented on
/// [`TitleField::value`].
pub(crate) fn title_value(input: &str, lines: &[Range<usize>]) -> String {
    let mut value = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            value.push('\n');
        }
        value.push_str(&input[line.clone()]);
    }
    value
}

/// Builds the nodes of a [`FountainDoc`].
#[derive(Default)]
struct TreeBuilder {
    doc: FountainDoc,
    diagnostics: Vec<Diagnostic>,
    blank_lines: usize,
    start: usize,
    /// Content of the current element.
    content: Vec<Inline>,
    /// Its content before the closer, once `content` is what trails that.
    closed: Option<Vec<Inline>>,
}

impl TreeBuilder {
    fn warn(&mut self, message: String, span: Span, code: &'static str) {
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(span)
                .with_code(code),
        );
    }

    fn block(&mut self, kind: BlockKind, blank_lines: usize, span: Span) {
        self.doc.blocks.push(Block {
            kind,
            blank_lines,
            span,
        });
    }
}

impl<'a> Sink<'a> for TreeBuilder {
    fn start_title_page(&mut self, blank_lines: usize) {
        self.doc.leading_blank_lines = blank_lines;
    }

    fn title_field(&mut self, buf: &'a str, key: &'a str, lines: &[Range<usize>], span: Span) {
        self.doc.title_page.push(TitleField {
            key: key.to_string(),
            value: title_value(buf, lines),
            span,
        });
    }

    fn start(&mut self, _element: Element, blank_lines: usize, start: usize) {
        self.blank_lines = blank_lines;
        self.start = start;
    }

    fn inlines(&mut self, pieces: Vec<Piece<'a>>) {
        inline::build_tree(pieces, &mut self.content);
    }

    fn line_break(&mut self, span: Span) {
        self.content.push(Inline::LineBreak { span });
    }

    fn trailing(&mut self) {
        self.closed = Some(std::mem::take(&mut self.content));
    }

    fn end(&mut self, element: Element, scene_number: Option<&'a str>, end: usize) {
        let last = std::mem::take(&mut self.content);
        let (content, trailing) = match self.closed.take() {
            Some(content) => (content, last),
            None => (last, Vec::new()),
        };
        let kind = match element {
            Element::Scene { forced } => BlockKind::SceneHeading {
                content,
                number: scene_number.map(str::to_string),
                trailing,
                forced,
            },
            Element::Action { forced } => BlockKind::Action { content, forced },
            Element::Character { forced, dual } => BlockKind::Character {
                content,
                forced,
                dual,
                trailing,
            },
            Element::Dialogue => BlockKind::Dialogue { content },
            Element::Parenthetical => BlockKind::Parenthetical { content },
            Element::Transition { forced } => BlockKind::Transition { content, forced },
            Element::Centered => BlockKind::Centered { content, trailing },
            Element::Lyric => BlockKind::Lyric { content },
            Element::Synopsis => BlockKind::Synopsis { content },
            Element::Section { level } => BlockKind::Section { level, content },
        };
        self.block(kind, self.blank_lines, Span::new(self.start, end));
    }

    fn note(&mut self, text: &'a str, blank_lines: usize, span: Span) {
        let text = text.to_string();
        self.block(BlockKind::Note { text }, blank_lines, span);
    }

    fn boneyard(&mut self, text: &'a str, same_line: bool, blank_lines: usize, span: Span) {
        let text = text.to_string();
        self.block(BlockKind::Boneyard { text, same_line }, blank_lines, span);
    }

    fn page_break(&mut self, equals: usize, blank_lines: usize, span: Span) {
        self.block(BlockKind::PageBreak { equals }, blank_lines, span);
    }

    fn end_document(&mut self, blank_lines: usize) {
        self.doc.trailing_blank_lines = blank_lines;
    }

    fn unclosed(&mut self, opener: &'static str, span: Span) {
        let (what, code) = if opener == "[[" {
            ("note", "fountain::unclosed-note")
        } else {
            ("boneyard", "fountain::unclosed-boneyard")
        };
        let message = format!("{what} is never closed; `{opener}` kept as text");
        self.warn(message, span, code);
    }

    fn too_deep(&mut self, line: Span) {
        let message = format!(
            "emphasis nested deeper than {} levels kept as text",
            inline::MAX_NESTING
        );
        self.warn(message, line, "fountain::emphasis-too-deep");
    }
}
