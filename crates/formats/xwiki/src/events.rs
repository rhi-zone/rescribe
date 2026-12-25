//! Event vocabulary and the pull iterator over XWiki source.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::{Diagnostic, Params, Span, XwikiDoc};
use crate::lexer::Src;
use crate::machine::{End, Image, Machine, MacroCall, Mode, Sink, Step, Style};
use crate::parse::TreeBuilder;

/// One structural or textual event.
///
/// Reference parser counterpart: `org.xwiki.rendering.listener.Listener`.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // ── Blocks ──────────────────────────────────────────────────────────────
    StartParagraph {
        params: Cow<'a, [(String, String)]>,
    },
    EndParagraph,
    StartHeading {
        level: u8,
        params: Cow<'a, [(String, String)]>,
    },
    EndHeading,
    /// `>` quotation; each line is a paragraph.
    StartBlockquote {
        params: Cow<'a, [(String, String)]>,
    },
    EndBlockquote,
    StartList {
        ordered: bool,
        params: Cow<'a, [(String, String)]>,
    },
    EndList,
    StartListItem {
        params: Cow<'a, [(String, String)]>,
    },
    EndListItem,
    StartDefinitionList {
        params: Cow<'a, [(String, String)]>,
    },
    EndDefinitionList,
    StartDefinitionItem {
        is_term: bool,
        params: Cow<'a, [(String, String)]>,
    },
    EndDefinitionItem,
    StartTable {
        params: Cow<'a, [(String, String)]>,
    },
    EndTable,
    StartTableRow {
        params: Cow<'a, [(String, String)]>,
    },
    EndTableRow,
    StartTableCell {
        is_header: bool,
        /// Written `!!` / `!=` rather than `|` / `|=`.
        bang: bool,
        params: Cow<'a, [(String, String)]>,
    },
    EndTableCell,
    /// `(((`. Occurs among blocks, and in the content of list items, table
    /// cells and headings.
    StartGroup {
        params: Cow<'a, [(String, String)]>,
    },
    EndGroup,
    CodeBlock {
        language: Option<Cow<'a, str>>,
        params: Cow<'a, [(String, String)]>,
        content: Cow<'a, str>,
        closed: bool,
    },
    VerbatimBlock {
        params: Cow<'a, [(String, String)]>,
        content: Cow<'a, str>,
        closed: bool,
    },
    HorizontalRule {
        params: Cow<'a, [(String, String)]>,
    },
    MacroBlock {
        name: Cow<'a, str>,
        params: Cow<'a, str>,
        /// `None` for `{{name/}}`.
        content: Option<Cow<'a, str>>,
        closed: bool,
    },
    EmptyLines {
        count: usize,
    },

    // ── Inlines ─────────────────────────────────────────────────────────────
    Text(Cow<'a, str>),
    SoftBreak,
    LineBreak,
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartUnderline,
    EndUnderline,
    StartStrikeout,
    EndStrikeout,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartMonospace,
    EndMonospace,
    StartFormat {
        params: Cow<'a, [(String, String)]>,
    },
    EndFormat,
    Verbatim {
        content: Cow<'a, str>,
        closed: bool,
    },
    MacroInline {
        name: Cow<'a, str>,
        params: Cow<'a, str>,
        content: Option<Cow<'a, str>>,
        closed: bool,
    },
    /// The label follows as inline events; none for `[[url]]`.
    StartLink {
        url: Cow<'a, str>,
        params: Cow<'a, [(String, String)]>,
        freestanding: bool,
    },
    EndLink,
    InlineImage {
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        params: Cow<'a, [(String, String)]>,
        freestanding: bool,
    },
    /// `[[caption>>image:url]]`; the caption follows as block events.
    StartCaptionedImage {
        url: Cow<'a, str>,
        alt: Option<Cow<'a, str>>,
        params: Cow<'a, [(String, String)]>,
    },
    EndCaptionedImage,
}

/// Event that borrows nothing.
pub type OwnedEvent = Event<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

fn own_params(p: Cow<'_, [(String, String)]>) -> Cow<'static, [(String, String)]> {
    Cow::Owned(p.into_owned())
}

impl Event<'_> {
    pub fn into_owned(self) -> OwnedEvent {
        use Event as E;
        match self {
            E::StartParagraph { params } => E::StartParagraph {
                params: own_params(params),
            },
            E::EndParagraph => E::EndParagraph,
            E::StartHeading { level, params } => E::StartHeading {
                level,
                params: own_params(params),
            },
            E::EndHeading => E::EndHeading,
            E::StartBlockquote { params } => E::StartBlockquote {
                params: own_params(params),
            },
            E::EndBlockquote => E::EndBlockquote,
            E::StartList { ordered, params } => E::StartList {
                ordered,
                params: own_params(params),
            },
            E::EndList => E::EndList,
            E::StartListItem { params } => E::StartListItem {
                params: own_params(params),
            },
            E::EndListItem => E::EndListItem,
            E::StartDefinitionList { params } => E::StartDefinitionList {
                params: own_params(params),
            },
            E::EndDefinitionList => E::EndDefinitionList,
            E::StartDefinitionItem { is_term, params } => E::StartDefinitionItem {
                is_term,
                params: own_params(params),
            },
            E::EndDefinitionItem => E::EndDefinitionItem,
            E::StartTable { params } => E::StartTable {
                params: own_params(params),
            },
            E::EndTable => E::EndTable,
            E::StartTableRow { params } => E::StartTableRow {
                params: own_params(params),
            },
            E::EndTableRow => E::EndTableRow,
            E::StartTableCell {
                is_header,
                bang,
                params,
            } => E::StartTableCell {
                is_header,
                bang,
                params: own_params(params),
            },
            E::EndTableCell => E::EndTableCell,
            E::StartGroup { params } => E::StartGroup {
                params: own_params(params),
            },
            E::EndGroup => E::EndGroup,
            E::CodeBlock {
                language,
                params,
                content,
                closed,
            } => E::CodeBlock {
                language: language.map(own),
                params: own_params(params),
                content: own(content),
                closed,
            },
            E::VerbatimBlock {
                params,
                content,
                closed,
            } => E::VerbatimBlock {
                params: own_params(params),
                content: own(content),
                closed,
            },
            E::HorizontalRule { params } => E::HorizontalRule {
                params: own_params(params),
            },
            E::MacroBlock {
                name,
                params,
                content,
                closed,
            } => E::MacroBlock {
                name: own(name),
                params: own(params),
                content: content.map(own),
                closed,
            },
            E::EmptyLines { count } => E::EmptyLines { count },
            E::Text(s) => E::Text(own(s)),
            E::SoftBreak => E::SoftBreak,
            E::LineBreak => E::LineBreak,
            E::StartBold => E::StartBold,
            E::EndBold => E::EndBold,
            E::StartItalic => E::StartItalic,
            E::EndItalic => E::EndItalic,
            E::StartUnderline => E::StartUnderline,
            E::EndUnderline => E::EndUnderline,
            E::StartStrikeout => E::StartStrikeout,
            E::EndStrikeout => E::EndStrikeout,
            E::StartSuperscript => E::StartSuperscript,
            E::EndSuperscript => E::EndSuperscript,
            E::StartSubscript => E::StartSubscript,
            E::EndSubscript => E::EndSubscript,
            E::StartMonospace => E::StartMonospace,
            E::EndMonospace => E::EndMonospace,
            E::StartFormat { params } => E::StartFormat {
                params: own_params(params),
            },
            E::EndFormat => E::EndFormat,
            E::Verbatim { content, closed } => E::Verbatim {
                content: own(content),
                closed,
            },
            E::MacroInline {
                name,
                params,
                content,
                closed,
            } => E::MacroInline {
                name: own(name),
                params: own(params),
                content: content.map(own),
                closed,
            },
            E::StartLink {
                url,
                params,
                freestanding,
            } => E::StartLink {
                url: own(url),
                params: own_params(params),
                freestanding,
            },
            E::EndLink => E::EndLink,
            E::InlineImage {
                url,
                alt,
                params,
                freestanding,
            } => E::InlineImage {
                url: own(url),
                alt: alt.map(own),
                params: own_params(params),
                freestanding,
            },
            E::StartCaptionedImage { url, alt, params } => E::StartCaptionedImage {
                url: own(url),
                alt: alt.map(own),
                params: own_params(params),
            },
            E::EndCaptionedImage => E::EndCaptionedImage,
        }
    }
}

/// Turns constructs into events and hands them to a function.
pub(crate) struct ToEvents<F>(pub F);

#[rustfmt::skip]
impl<'a, F: FnMut(Event<'a>)> Sink<'a> for ToEvents<F> {
    fn start_paragraph(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartParagraph { params: params.into() });
    }
    fn start_heading(&mut self, level: u8, params: Params, _: Span) {
        (self.0)(Event::StartHeading { level, params: params.into() });
    }
    fn start_blockquote(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartBlockquote { params: params.into() });
    }
    fn start_list(&mut self, ordered: bool, params: Params, _: Span) {
        (self.0)(Event::StartList { ordered, params: params.into() });
    }
    fn start_list_item(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartListItem { params: params.into() });
    }
    fn start_definition_list(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartDefinitionList { params: params.into() });
    }
    fn start_definition_item(&mut self, is_term: bool, params: Params, _: Span) {
        (self.0)(Event::StartDefinitionItem { is_term, params: params.into() });
    }
    fn start_table(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartTable { params: params.into() });
    }
    fn start_table_row(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartTableRow { params: params.into() });
    }
    fn start_table_cell(&mut self, is_header: bool, bang: bool, params: Params, _: Span) {
        (self.0)(Event::StartTableCell { is_header, bang, params: params.into() });
    }
    fn start_group(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartGroup { params: params.into() });
    }
    fn start_style(&mut self, style: Style, _: Span) {
        (self.0)(match style {
            Style::Bold => Event::StartBold,
            Style::Italic => Event::StartItalic,
            Style::Underline => Event::StartUnderline,
            Style::Strikeout => Event::StartStrikeout,
            Style::Superscript => Event::StartSuperscript,
            Style::Subscript => Event::StartSubscript,
            Style::Monospace => Event::StartMonospace,
        });
    }
    fn start_format(&mut self, params: Params, _: Span) {
        (self.0)(Event::StartFormat { params: params.into() });
    }
    fn start_link(&mut self, url: Cow<'a, str>, params: Params, freestanding: bool, _: Span) {
        (self.0)(Event::StartLink { url, params: params.into(), freestanding });
    }
    fn start_captioned_image(&mut self, image: Image<'a>, _: Span) {
        (self.0)(Event::StartCaptionedImage {
            url: image.url,
            alt: image.alt.map(Cow::Owned),
            params: image.params.into(),
        });
    }
    fn end(&mut self, what: End, _: usize) {
        (self.0)(match what {
            End::Paragraph => Event::EndParagraph,
            End::Heading => Event::EndHeading,
            End::Blockquote => Event::EndBlockquote,
            End::List => Event::EndList,
            End::ListItem => Event::EndListItem,
            End::DefinitionList => Event::EndDefinitionList,
            End::DefinitionItem => Event::EndDefinitionItem,
            End::Table => Event::EndTable,
            End::TableRow => Event::EndTableRow,
            End::TableCell => Event::EndTableCell,
            End::Group => Event::EndGroup,
            End::Style(Style::Bold) => Event::EndBold,
            End::Style(Style::Italic) => Event::EndItalic,
            End::Style(Style::Underline) => Event::EndUnderline,
            End::Style(Style::Strikeout) => Event::EndStrikeout,
            End::Style(Style::Superscript) => Event::EndSuperscript,
            End::Style(Style::Subscript) => Event::EndSubscript,
            End::Style(Style::Monospace) => Event::EndMonospace,
            End::Format => Event::EndFormat,
            End::Link => Event::EndLink,
            End::CaptionedImage => Event::EndCaptionedImage,
        });
    }
    fn code_block(&mut self, language: Option<String>, params: Params, content: Cow<'a, str>, closed: bool, _: Span) {
        let language = language.map(Cow::Owned);
        (self.0)(Event::CodeBlock { language, params: params.into(), content, closed });
    }
    fn verbatim_block(&mut self, params: Params, content: Cow<'a, str>, closed: bool, _: Span) {
        (self.0)(Event::VerbatimBlock { params: params.into(), content, closed });
    }
    fn horizontal_rule(&mut self, params: Params, _: Span) {
        (self.0)(Event::HorizontalRule { params: params.into() });
    }
    fn macro_block(&mut self, call: MacroCall<'a>, _: Span) {
        let MacroCall { name, params, content, closed } = call;
        (self.0)(Event::MacroBlock { name, params, content, closed });
    }
    fn empty_lines(&mut self, count: usize, _: Span) {
        (self.0)(Event::EmptyLines { count });
    }
    fn text(&mut self, text: Cow<'a, str>, _: Span) {
        (self.0)(Event::Text(text));
    }
    fn soft_break(&mut self, _: Span) {
        (self.0)(Event::SoftBreak);
    }
    fn line_break(&mut self, _: Span) {
        (self.0)(Event::LineBreak);
    }
    fn verbatim(&mut self, content: Cow<'a, str>, closed: bool, _: Span) {
        (self.0)(Event::Verbatim { content, closed });
    }
    fn macro_inline(&mut self, call: MacroCall<'a>, _: Span) {
        let MacroCall { name, params, content, closed } = call;
        (self.0)(Event::MacroInline { name, params, content, closed });
    }
    fn image(&mut self, image: Image<'a>, freestanding: bool, _: Span) {
        (self.0)(Event::InlineImage {
            url: image.url,
            alt: image.alt.map(Cow::Owned),
            params: image.params.into(),
            freestanding,
        });
    }
}

/// Pull iterator over the events of an in-memory document.
///
/// Holds the parser state and advances it one token at a time; the queue only
/// holds the events a single token gave rise to.
pub struct EventIter<'a> {
    src: Src<'a>,
    machine: Machine,
    queue: VecDeque<Event<'a>>,
    done: bool,
}

impl<'a> EventIter<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        EventIter {
            src: Src::complete(input),
            machine: Machine::new(Mode::Document),
            queue: VecDeque::new(),
            done: false,
        }
    }

    /// Take the diagnostics of the input read so far.
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.machine.diagnostics)
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            if self.done {
                return None;
            }
            let queue = &mut self.queue;
            let mut sink = ToEvents(|event| queue.push_back(event));
            match self.machine.step(self.src, &mut sink) {
                Step::Continue => {}
                Step::NeedMore | Step::Done => self.done = true,
            }
        }
    }
}

/// Iterate over the events of `input` without building a tree.
pub fn events<T: AsRef<[u8]> + ?Sized>(input: &T) -> EventIter<'_> {
    EventIter::new(input.as_ref())
}

/// Build a document from events. Spans are [`Span::NONE`]; unbalanced ends are
/// ignored and unclosed starts are closed.
pub fn collect_doc_from_events<'a>(events: impl IntoIterator<Item = Event<'a>>) -> XwikiDoc {
    let mut builder = TreeBuilder::default();
    for event in events {
        build(&mut builder, event);
    }
    builder.finish(0)
}

#[rustfmt::skip]
fn build(tree: &mut TreeBuilder, event: Event<'_>) {
    let none = Span::NONE;
    let own = |params: Cow<'_, [(String, String)]>| params.into_owned();
    match event {
        Event::StartParagraph { params } => tree.start_paragraph(own(params), none),
        Event::StartHeading { level, params } => tree.start_heading(level, own(params), none),
        Event::StartBlockquote { params } => tree.start_blockquote(own(params), none),
        Event::StartList { ordered, params } => tree.start_list(ordered, own(params), none),
        Event::StartListItem { params } => tree.start_list_item(own(params), none),
        Event::StartDefinitionList { params } => tree.start_definition_list(own(params), none),
        Event::StartDefinitionItem { is_term, params } => {
            tree.start_definition_item(is_term, own(params), none);
        }
        Event::StartTable { params } => tree.start_table(own(params), none),
        Event::StartTableRow { params } => tree.start_table_row(own(params), none),
        Event::StartTableCell { is_header, bang, params } => {
            tree.start_table_cell(is_header, bang, own(params), none);
        }
        Event::StartGroup { params } => tree.start_group(own(params), none),
        Event::StartBold => tree.start_style(Style::Bold, none),
        Event::StartItalic => tree.start_style(Style::Italic, none),
        Event::StartUnderline => tree.start_style(Style::Underline, none),
        Event::StartStrikeout => tree.start_style(Style::Strikeout, none),
        Event::StartSuperscript => tree.start_style(Style::Superscript, none),
        Event::StartSubscript => tree.start_style(Style::Subscript, none),
        Event::StartMonospace => tree.start_style(Style::Monospace, none),
        Event::StartFormat { params } => tree.start_format(own(params), none),
        Event::StartLink { url, params, freestanding } => {
            tree.start_link(url, own(params), freestanding, none);
        }
        Event::StartCaptionedImage { url, alt, params } => {
            let image = Image { url, alt: alt.map(Into::into), params: own(params) };
            tree.start_captioned_image(image, none);
        }
        Event::CodeBlock { language, params, content, closed } => {
            tree.code_block(language.map(Into::into), own(params), content, closed, none);
        }
        Event::VerbatimBlock { params, content, closed } => {
            tree.verbatim_block(own(params), content, closed, none);
        }
        Event::HorizontalRule { params } => tree.horizontal_rule(own(params), none),
        Event::MacroBlock { name, params, content, closed } => {
            tree.macro_block(MacroCall { name, params, content, closed }, none);
        }
        Event::EmptyLines { count } => tree.empty_lines(count, none),
        Event::Text(text) => tree.text(text, none),
        Event::SoftBreak => tree.soft_break(none),
        Event::LineBreak => tree.line_break(none),
        Event::Verbatim { content, closed } => tree.verbatim(content, closed, none),
        Event::MacroInline { name, params, content, closed } => {
            tree.macro_inline(MacroCall { name, params, content, closed }, none);
        }
        Event::InlineImage { url, alt, params, freestanding } => {
            let image = Image { url, alt: alt.map(Into::into), params: own(params) };
            tree.image(image, freestanding, none);
        }
        Event::EndParagraph
        | Event::EndHeading
        | Event::EndBlockquote
        | Event::EndList
        | Event::EndListItem
        | Event::EndDefinitionList
        | Event::EndDefinitionItem
        | Event::EndTable
        | Event::EndTableRow
        | Event::EndTableCell
        | Event::EndGroup
        | Event::EndBold
        | Event::EndItalic
        | Event::EndUnderline
        | Event::EndStrikeout
        | Event::EndSuperscript
        | Event::EndSubscript
        | Event::EndMonospace
        | Event::EndFormat
        | Event::EndLink
        | Event::EndCaptionedImage => tree.close(0),
    }
}

pub(crate) fn borrowed(params: &Params) -> Cow<'_, [(String, String)]> {
    Cow::Borrowed(params.as_slice())
}
