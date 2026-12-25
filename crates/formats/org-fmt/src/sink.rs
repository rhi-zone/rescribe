//! What the parser reports to: one method per construct, so that the tree
//! builder can make nodes and the event APIs can make events, neither by way of
//! the other.

use std::borrow::Cow;

use crate::ast::{CheckboxState, Diagnostic, LinkForm, ListKind, MathDelimiter, Span};
use crate::events::Event;

/// A construct that has contents, for saying which one ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Paragraph,
    Heading,
    Drawer,
    GreaterBlock,
    DynamicBlock,
    Verse,
    List,
    ListItem,
    ItemTag,
    Table,
    TableRow,
    TableCell,
    FootnoteDef,
    Affiliated,
    Caption,
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Superscript,
    Subscript,
    Link,
    FootnoteDefinition,
    RadioTarget,
}

impl Container {
    fn end_event(self) -> Event<'static> {
        match self {
            Container::Paragraph => Event::EndParagraph,
            Container::Heading => Event::EndHeading,
            Container::Drawer => Event::EndDrawer,
            Container::GreaterBlock => Event::EndGreaterBlock,
            Container::DynamicBlock => Event::EndDynamicBlock,
            Container::Verse => Event::EndVerse,
            Container::List => Event::EndList,
            Container::ListItem => Event::EndListItem,
            Container::ItemTag => Event::EndItemTag,
            Container::Table => Event::EndTable,
            Container::TableRow => Event::EndTableRow,
            Container::TableCell => Event::EndTableCell,
            Container::FootnoteDef => Event::EndBlockFootnoteDef,
            Container::Affiliated => Event::EndAffiliated,
            Container::Caption => Event::EndCaption,
            Container::Bold => Event::EndBold,
            Container::Italic => Event::EndItalic,
            Container::Underline => Event::EndUnderline,
            Container::Strikethrough => Event::EndStrikethrough,
            Container::Superscript => Event::EndSuperscript,
            Container::Subscript => Event::EndSubscript,
            Container::Link => Event::EndLink,
            Container::FootnoteDefinition => Event::EndFootnoteDefinition,
            Container::RadioTarget => Event::EndRadioTarget,
        }
    }
}

pub(crate) type Text<'s> = Cow<'s, str>;
pub(crate) type Pairs<'s> = Vec<(Text<'s>, Text<'s>)>;

/// Takes events, with the span [`Sink`] was given.
pub(crate) trait Receive<'s> {
    fn event(&mut self, event: Event<'s>, span: Span);
    fn diagnostic(&mut self, diagnostic: Diagnostic);
}

/// Turns what the parser reports into events.
pub(crate) struct AsEvents<R>(pub R);

macro_rules! constructs {
    ($life:lifetime: $($method:ident($($arg:ident: $ty:ty),*) = $event:expr;)*) => {
        /// A method that opens a [`Container`] gets a span of which only the
        /// start is meaningful; [`end`](Sink::end) gets all of it. The other
        /// methods report whole constructs.
        pub(crate) trait Sink<$life> {
            $(fn $method(&mut self, $($arg: $ty,)* span: Span);)*
            fn end(&mut self, container: Container, span: Span);
            fn diagnostic(&mut self, diagnostic: Diagnostic);
        }

        impl<$life, R: Receive<$life>> Sink<$life> for AsEvents<R> {
            $(fn $method(&mut self, $($arg: $ty,)* span: Span) {
                self.0.event($event, span);
            })*
            fn end(&mut self, container: Container, span: Span) {
                self.0.event(container.end_event(), span);
            }
            fn diagnostic(&mut self, diagnostic: Diagnostic) {
                self.0.diagnostic(diagnostic);
            }
        }
    };
}

constructs! { 's:
    paragraph() = Event::StartParagraph;
    heading(
        level: usize,
        todo: Option<Text<'s>>,
        priority: Option<Text<'s>>,
        commented: bool,
        tags: Vec<Text<'s>>
    ) = Event::StartHeading { level, todo, priority, commented, tags };
    planning(entries: Pairs<'s>) = Event::Planning { entries };
    property_drawer(properties: Pairs<'s>) = Event::PropertyDrawer { properties };
    drawer(name: Text<'s>) = Event::StartDrawer { name };
    greater_block(name: Text<'s>, parameters: Option<Text<'s>>)
        = Event::StartGreaterBlock { name, parameters };
    dynamic_block(arguments: Text<'s>) = Event::StartDynamicBlock { arguments };
    code_block(language: Option<Text<'s>>, header_args: Option<Text<'s>>, content: Text<'s>)
        = Event::CodeBlock { language, header_args, content };
    example(parameters: Option<Text<'s>>, content: Text<'s>)
        = Event::Example { parameters, content };
    raw_block(format: Text<'s>, parameters: Option<Text<'s>>, content: Text<'s>)
        = Event::RawBlock { format, parameters, content };
    comment_block(parameters: Option<Text<'s>>, content: Text<'s>)
        = Event::CommentBlock { parameters, content };
    verse(parameters: Option<Text<'s>>) = Event::StartVerse { parameters };
    fixed_width(content: Text<'s>) = Event::FixedWidth(content);
    comment(content: Text<'s>) = Event::Comment(content);
    latex_environment(source: Text<'s>) = Event::LatexEnvironment(source);
    horizontal_rule() = Event::HorizontalRule;
    keyword(key: Text<'s>, value: Text<'s>) = Event::Keyword { key, value };
    call_line(value: Text<'s>) = Event::CallLine(value);
    clock(value: Text<'s>) = Event::Clock(value);
    diary_sexp(value: Text<'s>) = Event::DiarySexp(value);
    table_el(source: Text<'s>) = Event::TableEl(source);
    list(kind: ListKind, indent: usize) = Event::StartList { kind, indent };
    list_item(bullet: Text<'s>, counter: Option<Text<'s>>, checkbox: Option<CheckboxState>)
        = Event::StartListItem { bullet, counter, checkbox };
    item_tag() = Event::StartItemTag;
    table() = Event::StartTable;
    table_row() = Event::StartTableRow;
    table_cell() = Event::StartTableCell;
    table_rule(text: Option<Text<'s>>) = Event::TableRule { text };
    table_formula(value: Text<'s>) = Event::TableFormula { value };
    footnote_def(label: Text<'s>) = Event::StartBlockFootnoteDef { label };
    affiliated() = Event::StartAffiliated;
    caption(short: Option<Text<'s>>) = Event::StartCaption { short };
    affiliated_keyword(key: Text<'s>, option: Option<Text<'s>>, value: Text<'s>)
        = Event::AffiliatedKeyword { key, option, value };

    text(text: Text<'s>) = Event::Text(text);
    soft_break() = Event::SoftBreak;
    line_break() = Event::LineBreak;
    bold() = Event::StartBold;
    italic() = Event::StartItalic;
    underline() = Event::StartUnderline;
    strikethrough() = Event::StartStrikethrough;
    superscript(braced: bool) = Event::StartSuperscript { braced };
    subscript(braced: bool) = Event::StartSubscript { braced };
    code(content: Text<'s>, verbatim: bool) = Event::InlineCode { content, verbatim };
    link(url: Text<'s>, form: LinkForm) = Event::StartLink { url, form };
    footnote_ref(label: Text<'s>) = Event::FootnoteRef { label };
    footnote_definition(label: Text<'s>) = Event::StartFootnoteDefinition { label };
    math(source: Text<'s>, delimiter: MathDelimiter) = Event::MathInline { source, delimiter };
    latex_macro(source: Text<'s>) = Event::LatexMacro(source);
    entity(name: Text<'s>, braces: bool) = Event::Entity { name, braces };
    timestamp(active: bool, value: Text<'s>, end: Option<Text<'s>>)
        = Event::Timestamp { active, value, end };
    export_snippet(backend: Text<'s>, value: Text<'s>) = Event::ExportSnippet { backend, value };
    macro_call(name: Text<'s>, arguments: Option<Text<'s>>) = Event::Macro { name, arguments };
    statistics_cookie(value: Text<'s>) = Event::StatisticsCookie(value);
    target(value: Text<'s>) = Event::Target(value);
    radio_target() = Event::StartRadioTarget;
    citation(style: Option<Text<'s>>, body: Text<'s>) = Event::Citation { style, body };
    source_inline(language: Text<'s>, header_args: Option<Text<'s>>, source: Text<'s>)
        = Event::SourceInline { language, header_args, source };
    babel_call(source: Text<'s>) = Event::BabelCall(source);
}
