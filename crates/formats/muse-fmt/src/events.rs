//! Streaming event types and the pull iterator.
//!
//! ```
//! let mut events = muse_fmt::events::events(b"* Hello\n\nA paragraph.\n");
//! assert_eq!(events.next(), Some(muse_fmt::MuseEvent::StartDocument));
//! ```

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::*;
use crate::machine::{Machine, Window};
use crate::sink::Sink;

/// A streaming event. Start and end events come in pairs and match the AST.
#[derive(Debug, Clone, PartialEq)]
pub enum MuseEvent<'a> {
    StartDocument,
    /// Directives come before all blocks.
    Directive {
        name: Cow<'a, str>,
        value: Cow<'a, str>,
    },
    EndDocument,
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
        anchor: Option<HeadingAnchor>,
    },
    EndHeading,
    StartBlockquote {
        syntax: BlockSyntax,
    },
    EndBlockquote,
    StartVerse {
        syntax: VerseSyntax,
    },
    EndVerse,
    StartVerseLine {
        indent: usize,
    },
    EndVerseLine,
    StartCenteredBlock {
        syntax: BlockSyntax,
    },
    EndCenteredBlock,
    StartRightBlock {
        syntax: BlockSyntax,
    },
    EndRightBlock,
    StartRegion {
        kind: RegionKind,
    },
    EndRegion,
    LiteralBlock {
        style: Option<Cow<'a, str>>,
        exact: bool,
        content: Cow<'a, str>,
    },
    SrcBlock {
        lang: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
    CodeBlock {
        content: Cow<'a, str>,
        syntax: CodeBlockSyntax,
    },
    Comment {
        content: Cow<'a, str>,
        syntax: CommentSyntax,
    },
    GridTable {
        content: Cow<'a, str>,
    },
    EvaluatedBlock {
        source: Cow<'a, str>,
    },
    StartTable,
    EndTable,
    StartTableRow {
        kind: RowKind,
    },
    EndTableRow,
    StartTableCell,
    EndTableCell,
    StartList {
        kind: ListKind,
        /// See [`Block::List`].
        indent: usize,
    },
    EndList,
    StartListItem,
    EndListItem,
    StartDefinitionList {
        indent: usize,
    },
    EndDefinitionList,
    /// Starts a new item. The descriptions up to the next term belong to it.
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartDefinitionDesc,
    EndDefinitionDesc,
    HorizontalRule,
    PageBreak,
    StartFootnoteDef {
        label: Cow<'a, str>,
        secondary: bool,
    },
    EndFootnoteDef,

    /// Never followed directly by another `Text`.
    Text(Cow<'a, str>),
    SoftBreak,
    NonBreakingSpace,
    StartBold {
        syntax: MarkupSyntax,
    },
    EndBold,
    StartItalic {
        syntax: MarkupSyntax,
    },
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikethrough,
    EndStrikethrough,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartSpan {
        kind: SpanKind,
    },
    EndSpan,
    Code {
        content: Cow<'a, str>,
        syntax: MarkupSyntax,
    },
    FootnoteRef {
        label: Cow<'a, str>,
        secondary: bool,
    },
    LineBreak,
    Anchor {
        name: Cow<'a, str>,
    },
    StartLink {
        url: Cow<'a, str>,
    },
    EndLink,
    StartImage {
        src: Cow<'a, str>,
        options: Option<Cow<'a, str>>,
    },
    EndImage,
    Ruby {
        base: Cow<'a, str>,
        text: Cow<'a, str>,
    },
    Math(Cow<'a, str>),
    Evaluated {
        source: Cow<'a, str>,
    },
    Literal {
        style: Option<Cow<'a, str>>,
        exact: bool,
        content: Cow<'a, str>,
    },
    Cite {
        kind: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedMuseEvent = MuseEvent<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl MuseEvent<'_> {
    pub fn into_owned(self) -> OwnedMuseEvent {
        use MuseEvent::*;
        match self {
            Directive { name, value } => Directive {
                name: own(name),
                value: own(value),
            },
            LiteralBlock {
                style,
                exact,
                content,
            } => LiteralBlock {
                style: style.map(own),
                exact,
                content: own(content),
            },
            SrcBlock { lang, content } => SrcBlock {
                lang: lang.map(own),
                content: own(content),
            },
            CodeBlock { content, syntax } => CodeBlock {
                content: own(content),
                syntax,
            },
            Comment { content, syntax } => Comment {
                content: own(content),
                syntax,
            },
            GridTable { content } => GridTable {
                content: own(content),
            },
            StartFootnoteDef { label, secondary } => StartFootnoteDef {
                label: own(label),
                secondary,
            },
            Text(s) => Text(own(s)),
            Code { content, syntax } => Code {
                content: own(content),
                syntax,
            },
            FootnoteRef { label, secondary } => FootnoteRef {
                label: own(label),
                secondary,
            },
            Anchor { name } => Anchor { name: own(name) },
            StartLink { url } => StartLink { url: own(url) },
            StartImage { src, options } => StartImage {
                src: own(src),
                options: options.map(own),
            },
            Ruby { base, text } => Ruby {
                base: own(base),
                text: own(text),
            },
            Math(s) => Math(own(s)),
            Evaluated { source } => Evaluated {
                source: own(source),
            },
            EvaluatedBlock { source } => EvaluatedBlock {
                source: own(source),
            },
            Literal {
                style,
                exact,
                content,
            } => Literal {
                style: style.map(own),
                exact,
                content: own(content),
            },
            Cite { kind, content } => Cite {
                kind: kind.map(own),
                content: own(content),
            },
            StartDocument => StartDocument,
            EndDocument => EndDocument,
            StartParagraph => StartParagraph,
            EndParagraph => EndParagraph,
            StartHeading { level, anchor } => StartHeading { level, anchor },
            EndHeading => EndHeading,
            StartBlockquote { syntax } => StartBlockquote { syntax },
            EndBlockquote => EndBlockquote,
            StartVerse { syntax } => StartVerse { syntax },
            EndVerse => EndVerse,
            StartVerseLine { indent } => StartVerseLine { indent },
            EndVerseLine => EndVerseLine,
            StartCenteredBlock { syntax } => StartCenteredBlock { syntax },
            EndCenteredBlock => EndCenteredBlock,
            StartRightBlock { syntax } => StartRightBlock { syntax },
            EndRightBlock => EndRightBlock,
            StartRegion { kind } => StartRegion { kind },
            EndRegion => EndRegion,
            StartTable => StartTable,
            EndTable => EndTable,
            StartTableRow { kind } => StartTableRow { kind },
            EndTableRow => EndTableRow,
            StartTableCell => StartTableCell,
            EndTableCell => EndTableCell,
            StartList { kind, indent } => StartList { kind, indent },
            EndList => EndList,
            StartListItem => StartListItem,
            EndListItem => EndListItem,
            StartDefinitionList { indent } => StartDefinitionList { indent },
            EndDefinitionList => EndDefinitionList,
            StartDefinitionTerm => StartDefinitionTerm,
            EndDefinitionTerm => EndDefinitionTerm,
            StartDefinitionDesc => StartDefinitionDesc,
            EndDefinitionDesc => EndDefinitionDesc,
            HorizontalRule => HorizontalRule,
            PageBreak => PageBreak,
            EndFootnoteDef => EndFootnoteDef,
            SoftBreak => SoftBreak,
            NonBreakingSpace => NonBreakingSpace,
            StartBold { syntax } => StartBold { syntax },
            EndBold => EndBold,
            StartItalic { syntax } => StartItalic { syntax },
            EndItalic => EndItalic,
            StartUnderline => StartUnderline,
            EndUnderline => EndUnderline,
            StartStrikethrough => StartStrikethrough,
            EndStrikethrough => EndStrikethrough,
            StartSuperscript => StartSuperscript,
            EndSuperscript => EndSuperscript,
            StartSubscript => StartSubscript,
            EndSubscript => EndSubscript,
            StartSpan { kind } => StartSpan { kind },
            EndSpan => EndSpan,
            LineBreak => LineBreak,
            EndLink => EndLink,
            EndImage => EndImage,
        }
    }
}

/// Takes events, built from what the parser reports.
pub(crate) trait EventSink<'a> {
    fn event(&mut self, event: MuseEvent<'a>);
}

impl<'a, T: EventSink<'a>> Sink<'a> for T {
    fn diagnostic(&mut self, _: Diagnostic) {}

    fn start_document(&mut self) {
        self.event(MuseEvent::StartDocument);
    }
    fn end_document(&mut self, _: Span) {
        self.event(MuseEvent::EndDocument);
    }
    fn directive(&mut self, name: Cow<'a, str>, value: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Directive { name, value });
    }

    fn start_paragraph(&mut self) {
        self.event(MuseEvent::StartParagraph);
    }
    fn end_paragraph(&mut self, _: Span) {
        self.event(MuseEvent::EndParagraph);
    }
    fn start_heading(&mut self, level: u8, anchor: Option<&HeadingAnchor>) {
        self.event(MuseEvent::StartHeading {
            level,
            anchor: anchor.cloned(),
        });
    }
    fn end_heading(&mut self, _: u8, _: Option<HeadingAnchor>, _: Span) {
        self.event(MuseEvent::EndHeading);
    }
    fn start_quote(&mut self, syntax: BlockSyntax) {
        self.event(MuseEvent::StartBlockquote { syntax });
    }
    fn end_quote(&mut self, _: BlockSyntax, _: Span) {
        self.event(MuseEvent::EndBlockquote);
    }
    fn start_center(&mut self, syntax: BlockSyntax) {
        self.event(MuseEvent::StartCenteredBlock { syntax });
    }
    fn end_center(&mut self, _: BlockSyntax, _: Span) {
        self.event(MuseEvent::EndCenteredBlock);
    }
    fn start_right(&mut self, syntax: BlockSyntax) {
        self.event(MuseEvent::StartRightBlock { syntax });
    }
    fn end_right(&mut self, _: BlockSyntax, _: Span) {
        self.event(MuseEvent::EndRightBlock);
    }
    fn start_region(&mut self, kind: &RegionKind) {
        self.event(MuseEvent::StartRegion { kind: kind.clone() });
    }
    fn end_region(&mut self, _: RegionKind, _: Span) {
        self.event(MuseEvent::EndRegion);
    }
    fn start_verse(&mut self, syntax: VerseSyntax) {
        self.event(MuseEvent::StartVerse { syntax });
    }
    fn end_verse(&mut self, _: VerseSyntax, _: Span) {
        self.event(MuseEvent::EndVerse);
    }
    fn start_verse_line(&mut self, indent: usize) {
        self.event(MuseEvent::StartVerseLine { indent });
    }
    fn end_verse_line(&mut self, _: usize, _: Span) {
        self.event(MuseEvent::EndVerseLine);
    }
    fn start_note(&mut self, label: &Cow<'a, str>, secondary: bool) {
        self.event(MuseEvent::StartFootnoteDef {
            label: label.clone(),
            secondary,
        });
    }
    fn end_note(&mut self, _: String, _: bool, _: Span) {
        self.event(MuseEvent::EndFootnoteDef);
    }
    fn start_list(&mut self, kind: ListKind, indent: usize) {
        self.event(MuseEvent::StartList { kind, indent });
    }
    fn end_list(&mut self, _: ListKind, _: usize, _: Span) {
        self.event(MuseEvent::EndList);
    }
    fn start_item(&mut self) {
        self.event(MuseEvent::StartListItem);
    }
    fn end_item(&mut self, _: Span) {
        self.event(MuseEvent::EndListItem);
    }
    fn start_definitions(&mut self, indent: usize) {
        self.event(MuseEvent::StartDefinitionList { indent });
    }
    fn end_definitions(&mut self, _: usize, _: Span) {
        self.event(MuseEvent::EndDefinitionList);
    }
    fn start_term(&mut self) {
        self.event(MuseEvent::StartDefinitionTerm);
    }
    fn end_term(&mut self, _: Span) {
        self.event(MuseEvent::EndDefinitionTerm);
    }
    fn start_description(&mut self) {
        self.event(MuseEvent::StartDefinitionDesc);
    }
    fn end_description(&mut self, _: Span) {
        self.event(MuseEvent::EndDefinitionDesc);
    }
    fn start_table(&mut self) {
        self.event(MuseEvent::StartTable);
    }
    fn end_table(&mut self, _: Span) {
        self.event(MuseEvent::EndTable);
    }
    fn start_row(&mut self, kind: &RowKind) {
        self.event(MuseEvent::StartTableRow { kind: kind.clone() });
    }
    fn end_row(&mut self, _: RowKind, _: Span) {
        self.event(MuseEvent::EndTableRow);
    }
    fn start_cell(&mut self) {
        self.event(MuseEvent::StartTableCell);
    }
    fn end_cell(&mut self, _: Span) {
        self.event(MuseEvent::EndTableCell);
    }
    fn code_block(&mut self, content: Cow<'a, str>, syntax: CodeBlockSyntax, _: Span) {
        self.event(MuseEvent::CodeBlock { content, syntax });
    }
    fn src_block(&mut self, lang: Option<String>, content: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::SrcBlock {
            lang: lang.map(Cow::Owned),
            content,
        });
    }
    fn literal_block(
        &mut self,
        style: Option<String>,
        exact: bool,
        content: Cow<'a, str>,
        _: Span,
    ) {
        self.event(MuseEvent::LiteralBlock {
            style: style.map(Cow::Owned),
            exact,
            content,
        });
    }
    fn comment(&mut self, content: Cow<'a, str>, syntax: CommentSyntax, _: Span) {
        self.event(MuseEvent::Comment { content, syntax });
    }
    fn grid_table(&mut self, content: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::GridTable { content });
    }
    fn evaluated_block(&mut self, source: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::EvaluatedBlock { source });
    }
    fn horizontal_rule(&mut self, _: Span) {
        self.event(MuseEvent::HorizontalRule);
    }
    fn page_break(&mut self, _: Span) {
        self.event(MuseEvent::PageBreak);
    }
    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Text(text));
    }
    fn soft_break(&mut self, _: Span) {
        self.event(MuseEvent::SoftBreak);
    }
    fn line_break(&mut self, _: Span) {
        self.event(MuseEvent::LineBreak);
    }
    fn no_break_space(&mut self, _: Span) {
        self.event(MuseEvent::NonBreakingSpace);
    }
    fn start_bold(&mut self, syntax: MarkupSyntax) {
        self.event(MuseEvent::StartBold { syntax });
    }
    fn end_bold(&mut self, _: MarkupSyntax, _: Span) {
        self.event(MuseEvent::EndBold);
    }
    fn start_italic(&mut self, syntax: MarkupSyntax) {
        self.event(MuseEvent::StartItalic { syntax });
    }
    fn end_italic(&mut self, _: MarkupSyntax, _: Span) {
        self.event(MuseEvent::EndItalic);
    }
    fn start_underline(&mut self) {
        self.event(MuseEvent::StartUnderline);
    }
    fn end_underline(&mut self, _: Span) {
        self.event(MuseEvent::EndUnderline);
    }
    fn start_strikethrough(&mut self) {
        self.event(MuseEvent::StartStrikethrough);
    }
    fn end_strikethrough(&mut self, _: Span) {
        self.event(MuseEvent::EndStrikethrough);
    }
    fn start_superscript(&mut self) {
        self.event(MuseEvent::StartSuperscript);
    }
    fn end_superscript(&mut self, _: Span) {
        self.event(MuseEvent::EndSuperscript);
    }
    fn start_subscript(&mut self) {
        self.event(MuseEvent::StartSubscript);
    }
    fn end_subscript(&mut self, _: Span) {
        self.event(MuseEvent::EndSubscript);
    }
    fn start_span(&mut self, kind: &SpanKind) {
        self.event(MuseEvent::StartSpan { kind: kind.clone() });
    }
    fn end_span(&mut self, _: SpanKind, _: Span) {
        self.event(MuseEvent::EndSpan);
    }
    fn start_link(&mut self, url: &Cow<'a, str>) {
        self.event(MuseEvent::StartLink { url: url.clone() });
    }
    fn end_link(&mut self, _: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::EndLink);
    }
    fn start_image(&mut self, src: &Cow<'a, str>, options: Option<&Cow<'a, str>>) {
        self.event(MuseEvent::StartImage {
            src: src.clone(),
            options: options.cloned(),
        });
    }
    fn end_image(&mut self, _: Cow<'a, str>, _: Option<Cow<'a, str>>, _: Span) {
        self.event(MuseEvent::EndImage);
    }
    fn code(&mut self, content: Cow<'a, str>, syntax: MarkupSyntax, _: Span) {
        self.event(MuseEvent::Code { content, syntax });
    }
    fn footnote_ref(&mut self, label: Cow<'a, str>, secondary: bool, _: Span) {
        self.event(MuseEvent::FootnoteRef { label, secondary });
    }
    fn anchor(&mut self, name: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Anchor { name });
    }
    fn ruby(&mut self, base: Cow<'a, str>, text: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Ruby { base, text });
    }
    fn math(&mut self, content: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Math(content));
    }
    fn literal(&mut self, style: Option<String>, exact: bool, content: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Literal {
            style: style.map(Cow::Owned),
            exact,
            content,
        });
    }
    fn cite(&mut self, kind: Option<String>, content: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Cite {
            kind: kind.map(Cow::Owned),
            content,
        });
    }
    fn evaluated(&mut self, source: Cow<'a, str>, _: Span) {
        self.event(MuseEvent::Evaluated { source });
    }
}

struct Queue<'a>(VecDeque<MuseEvent<'a>>);

impl<'a> EventSink<'a> for Queue<'a> {
    fn event(&mut self, event: MuseEvent<'a>) {
        self.0.push_back(event);
    }
}

/// Parses `input` as it is iterated, a line at a time. Holds the events of the
/// lines read so far that haven't been taken yet.
pub struct EventIter<'a> {
    input: &'a [u8],
    pos: usize,
    machine: Machine,
    queue: Queue<'a>,
    done: bool,
}

/// Iterate over the events of a Muse document.
pub fn events(input: &[u8]) -> EventIter<'_> {
    EventIter {
        input,
        pos: 0,
        machine: Machine::default(),
        queue: Queue(VecDeque::new()),
        done: false,
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = MuseEvent<'a>;

    fn next(&mut self) -> Option<MuseEvent<'a>> {
        loop {
            if let Some(event) = self.queue.0.pop_front() {
                return Some(event);
            }
            if self.done {
                return None;
            }
            let window = Window {
                bytes: self.input,
                base: 0,
            };
            match self.machine.start(&mut self.queue) {
                true => {}
                false if self.pos < self.input.len() => {
                    let end = crate::scan::line_end(self.input, self.pos);
                    self.machine.line(window, self.pos, end, &mut self.queue);
                    self.pos = end + 1;
                }
                false => {
                    self.machine
                        .finish(window, self.input.len(), &mut self.queue);
                    self.done = true;
                }
            }
        }
    }
}
