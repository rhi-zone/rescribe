//! What the block machine and the tree walk report to: one method per
//! construct. `parse()` implements it by building nodes, and the event APIs by
//! building events.

use crate::ast::*;
use crate::events::{Event, EventKind};
use rescribe_format_api::{Diagnostic, Span};
use std::borrow::Cow;

/// Copies borrowed text.
trait Own {
    type Owned;
    fn own(self) -> Self::Owned;
}

impl Own for Cow<'_, str> {
    type Owned = Cow<'static, str>;
    fn own(self) -> Cow<'static, str> {
        Cow::Owned(self.into_owned())
    }
}

impl<T: Own> Own for Vec<T> {
    type Owned = Vec<T::Owned>;
    fn own(self) -> Self::Owned {
        self.into_iter().map(T::own).collect()
    }
}

impl Own for DirectiveHead<'_> {
    type Owned = DirectiveHead<'static>;
    fn own(self) -> Self::Owned {
        self.into_owned()
    }
}

macro_rules! owns_itself {
    ($($t:ty),*) => { $(
        impl Own for $t {
            type Owned = $t;
            fn own(self) -> $t {
                self
            }
        }
    )* };
}

owns_itself!(
    bool,
    char,
    i64,
    usize,
    ListMarker,
    LiteralKind,
    LinkKind,
    RefKind,
    Option<RefKind>,
    Option<Adornment>
);

macro_rules! constructs {
    (
        elements { $( $start:ident $name:ident $({ $($field:ident : $ty:ty),* })?; )* }
        leaves { $( $leaf:ident ( $($arg:ident : $arg_ty:ty),* ) $event:expr; )* }
    ) => {
        /// An element that encloses other events. See the [`Block`] and
        /// [`Inline`] variants of the same names for the fields.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Tag<'a> { $( $name $({ $($field: $ty),* })? ),* }

        /// The kind of a [`Tag`], carried by [`EventKind::End`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum TagEnd { $( $name ),* }

        impl Tag<'_> {
            pub fn end(&self) -> TagEnd {
                match self { $( Tag::$name $({ $($field: _),* })? => TagEnd::$name ),* }
            }

            pub fn into_owned(self) -> Tag<'static> {
                match self {
                    $( Tag::$name $({ $($field),* })?
                        => Tag::$name $({ $($field: $field.own()),* })? ),*
                }
            }
        }

        /// `at` is the offset where an element starts; its span comes with `end`.
        pub(crate) trait Sink<'a> {
            $( fn $start(&mut self, $($($field: $ty,)*)? at: usize); )*
            fn end(&mut self, tag: TagEnd, span: Span);
            $( fn $leaf(&mut self, $($arg: $arg_ty,)* span: Span); )*
            fn diagnostic(&mut self, diagnostic: Diagnostic);
        }

        impl<'a, F: FnMut(Event<'a>)> Sink<'a> for EventSink<'_, F> {
            $( fn $start(&mut self, $($($field: $ty,)*)? at: usize) {
                let kind = EventKind::Start(Tag::$name $({ $($field),* })?);
                (self.emit)(Event { kind, span: Span::new(at, at) });
            } )*
            fn end(&mut self, tag: TagEnd, span: Span) {
                (self.emit)(Event { kind: EventKind::End(tag), span });
            }
            $( fn $leaf(&mut self, $($arg: $arg_ty,)* span: Span) {
                (self.emit)(Event { kind: $event, span });
            } )*
            fn diagnostic(&mut self, diagnostic: Diagnostic) {
                self.diagnostics.push(diagnostic);
            }
        }

        impl<'a, T: Sink<'static>> Sink<'a> for Owned<'_, T> {
            $( fn $start(&mut self, $($($field: $ty,)*)? at: usize) {
                self.0.$start($($($field.own(),)*)? at);
            } )*
            fn end(&mut self, tag: TagEnd, span: Span) {
                self.0.end(tag, span);
            }
            $( fn $leaf(&mut self, $($arg: $arg_ty,)* span: Span) {
                self.0.$leaf($($arg.own(),)* span);
            } )*
            fn diagnostic(&mut self, diagnostic: Diagnostic) {
                self.0.diagnostic(diagnostic);
            }
        }
    };
}

/// Turns constructs into events.
pub(crate) struct EventSink<'k, F> {
    pub emit: F,
    pub diagnostics: &'k mut Vec<Diagnostic>,
}

/// Copies text on its way to another sink, so that the result outlives the
/// source.
pub(crate) struct Owned<'k, T>(pub &'k mut T);

constructs! {
    elements {
        start_paragraph Paragraph;
        start_heading Heading { level: i64, adornment: Option<Adornment> };
        start_blockquote Blockquote;
        start_attribution Attribution;
        start_list List { marker: ListMarker };
        start_list_item ListItem;
        start_definition_list DefinitionList;
        start_definition_item DefinitionItem;
        start_definition_term DefinitionTerm;
        start_classifier Classifier;
        start_field_list FieldList;
        start_field Field;
        start_field_name FieldName;
        start_option_list OptionList;
        start_option_item OptionItem { options: Vec<Cow<'a, str>> };
        start_line_block LineBlock;
        start_line Line { indent: usize };
        start_table Table;
        start_table_row TableRow { is_header: bool };
        start_table_cell TableCell { colspan: usize, rowspan: usize };
        start_footnote_def FootnoteDef { label: Cow<'a, str> };
        start_citation_def CitationDef { label: Cow<'a, str> };
        start_substitution_def SubstitutionDef { name: Cow<'a, str> };
        start_directive Directive { head: DirectiveHead<'a> };
        start_directive_title DirectiveTitle;
        start_parsed_literal ParsedLiteral { head: DirectiveHead<'a> };
        start_emphasis Emphasis;
        start_strong Strong;
        start_role Role { role: Cow<'a, str> };
        start_link Link { url: Cow<'a, str>, kind: LinkKind };
        start_reference Reference { name: Cow<'a, str>, kind: RefKind };
    }
    leaves {
        horizontal_rule(marker: char) EventKind::HorizontalRule { marker };
        literal_block(kind: LiteralKind, content: Cow<'a, str>)
            EventKind::LiteralBlock { kind, content };
        literal_directive(head: DirectiveHead<'a>, content: Cow<'a, str>)
            EventKind::LiteralDirective { head, content };
        target(name: Cow<'a, str>, url: Cow<'a, str>, indirect: bool)
            EventKind::Target { name, url, indirect };
        comment(content: Cow<'a, str>) EventKind::Comment(content);
        text(content: Cow<'a, str>) EventKind::Text(content);
        soft_break() EventKind::SoftBreak;
        code(content: Cow<'a, str>) EventKind::Code(content);
        raw_role(role: Cow<'a, str>, content: Cow<'a, str>)
            EventKind::RawRole { role, content };
        footnote_ref(label: Cow<'a, str>) EventKind::FootnoteRef { label };
        citation_ref(label: Cow<'a, str>) EventKind::CitationRef { label };
        substitution_ref(name: Cow<'a, str>, reference: Option<RefKind>)
            EventKind::SubstitutionRef { name, reference };
        inline_target(name: Cow<'a, str>) EventKind::InlineTarget(name);
    }
}
