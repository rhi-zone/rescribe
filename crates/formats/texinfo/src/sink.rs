//! What the parser and the tree walker report to.

use std::borrow::Cow;

use crate::ast::*;
use crate::events::Event;

/// Declares [`Sink`] and the implementations that treat all constructs alike.
macro_rules! sink {
    ($a:lifetime; $($method:ident($($arg:ident: $type:ty),*) => $event:expr;)*) => {
        /// Receives constructs in document order. See the AST node or [`Event`] of the same name
        /// for what the arguments mean.
        ///
        /// `span` is the construct's own text: for a `start_*`, the opening syntax, and for an
        /// `end_*`, the closing syntax, or an empty span at the construct's end if it has none.
        pub(crate) trait Sink<$a> {
            $(fn $method(&mut self, $($arg: $type,)* span: Span);)*

            fn diagnostic(&mut self, _code: &'static str, _message: &str, _span: Span) {}
        }

        impl<$a, S: Sink<$a>> Sink<$a> for WithoutSpans<S> {
            $(fn $method(&mut self, $($arg: $type,)* _span: Span) {
                self.0.$method($($arg,)* Span::NONE);
            })*
        }

        #[cfg(any(
            feature = "reader-streaming",
            feature = "reader-batch",
            feature = "writer-builder"
        ))]
        impl<$a, F: FnMut(Event<$a>)> Sink<$a> for EventSink<F> {
            $(fn $method(&mut self, $($arg: $type,)* _span: Span) {
                (self.0)($event)
            })*
        }
    };
}

/// Passes each construct on with [`Span::NONE`].
pub(crate) struct WithoutSpans<S>(pub(crate) S);

/// Passes each construct to a function as an [`Event`].
#[cfg(any(
    feature = "reader-streaming",
    feature = "reader-batch",
    feature = "writer-builder"
))]
pub(crate) struct EventSink<F>(pub(crate) F);

sink! {
    'a;
    start_heading(level: u8, kind: HeadingKind) => Event::StartHeading { level, kind };
    end_heading() => Event::EndHeading;
    start_paragraph() => Event::StartParagraph;
    end_paragraph() => Event::EndParagraph;
    start_preformatted() => Event::StartPreformatted;
    end_preformatted() => Event::EndPreformatted;
    start_environment(command: Environment) => Event::StartEnvironment { command };
    start_argument() => Event::StartArgument;
    end_argument() => Event::EndArgument;
    end_environment() => Event::EndEnvironment;
    start_list(ordered: bool, marker: Option<Cow<'a, str>>) => Event::StartList { ordered, marker };
    end_list() => Event::EndList;
    start_list_item() => Event::StartListItem;
    end_list_item() => Event::EndListItem;
    start_definition_list(command: TableCommand, format: Cow<'a, str>)
        => Event::StartDefinitionList { command, format };
    end_definition_list() => Event::EndDefinitionList;
    start_definition_item() => Event::StartDefinitionItem;
    end_definition_item() => Event::EndDefinitionItem;
    start_definition_term(itemx: bool) => Event::StartDefinitionTerm { itemx };
    end_definition_term() => Event::EndDefinitionTerm;
    start_table(columns: Cow<'a, str>) => Event::StartTable { columns };
    end_table() => Event::EndTable;
    start_table_row(is_header: bool) => Event::StartTableRow { is_header };
    end_table_row() => Event::EndTableRow;
    start_table_cell() => Event::StartTableCell;
    end_table_cell() => Event::EndTableCell;
    start_menu_entry(name: Option<Cow<'a, str>>, node: Cow<'a, str>, separator: Cow<'a, str>)
        => Event::StartMenuEntry { name, node, separator };
    end_menu_entry() => Event::EndMenuEntry;
    start_raw_block(command: RawCommand, argument: Cow<'a, str>)
        => Event::StartRawBlock { command, argument };
    raw_text(text: Cow<'a, str>) => Event::RawText(text);
    end_raw_block() => Event::EndRawBlock;
    conditional(command: Conditional, argument: Option<Cow<'a, str>>)
        => Event::Conditional { command, argument };
    directive(name: Cow<'a, str>, argument: Cow<'a, str>) => Event::Directive { name, argument };
    start_text_line(command: Cow<'a, str>) => Event::StartTextLine { command };
    end_text_line() => Event::EndTextLine;

    text(text: Cow<'a, str>) => Event::Text(text);
    soft_break() => Event::SoftBreak;
    line_break() => Event::LineBreak;
    start_styled(style: Style) => Event::StartStyled { style };
    end_styled() => Event::EndStyled;
    start_command(command: ArgCommand) => Event::StartCommand { command };
    next_argument() => Event::NextArgument;
    end_command() => Event::EndCommand;
    start_note(command: NoteCommand) => Event::StartNote { command };
    end_note() => Event::EndNote;
    start_accent(accent: Accent, braced: bool) => Event::StartAccent { accent, braced };
    end_accent() => Event::EndAccent;
    start_group() => Event::StartGroup;
    end_group() => Event::EndGroup;
    start_unknown(name: Cow<'a, str>, braced: bool) => Event::StartUnknown { name, braced };
    end_unknown() => Event::EndUnknown;
    symbol(kind: SymbolKind) => Event::Symbol(kind);
    verb(delimiter: char, content: Cow<'a, str>) => Event::Verb { delimiter, content };
    raw(command: RawInlineCommand, content: Cow<'a, str>) => Event::Raw { command, content };
}
