//! `emit`: the streaming [`Writer`] fed from a tree.

use std::borrow::Cow;
use std::slice::Iter;

#[cfg(feature = "writer-builder")]
use crate::ast::Diagnostic;
use crate::ast::{AffiliatedKeyword, Block, Inline, ListItem, OrgDoc, TableCell, TableRow};
use crate::events::Event;
#[cfg(feature = "writer-builder")]
use crate::writer::Writer;

#[cfg(feature = "writer-builder")]
pub(crate) fn build(doc: &OrgDoc) -> (Vec<u8>, Vec<Diagnostic>) {
    let mut writer = Writer::new(Vec::new());
    for event in doc.ast_events() {
        writer.write_event(event);
    }
    writer.finish_with_diagnostics()
}

impl OrgDoc {
    /// [`Emit::emit`](rescribe_format_api::Emit), and what Org could not
    /// represent; see [`Writer`].
    #[cfg(feature = "writer-builder")]
    pub fn emit_with_diagnostics(&self) -> (Vec<u8>, Vec<Diagnostic>) {
        build(self)
    }

    /// The events this tree corresponds to, borrowed from it: what
    /// [`crate::events`] gives for the document the tree was parsed from.
    pub fn ast_events(&self) -> AstEvents<'_> {
        AstEvents {
            stack: vec![Step::Blocks(self.blocks.iter())],
        }
    }
}

/// Iterator returned by [`OrgDoc::ast_events`]. Walks the tree with an explicit
/// stack, so depth is limited by memory only.
pub struct AstEvents<'a> {
    stack: Vec<Step<'a>>,
}

enum Step<'a> {
    Blocks(Iter<'a, Block>),
    Block(&'a Block),
    Inlines(Iter<'a, Inline>),
    Items(Iter<'a, ListItem>),
    Rows(Iter<'a, TableRow>),
    Cells(Iter<'a, TableCell>),
    Formulas(Iter<'a, String>),
    Keywords(Iter<'a, AffiliatedKeyword>),
    Tag(&'a [Inline]),
    Event(Event<'a>),
}

fn text(s: &str) -> Cow<'_, str> {
    Cow::Borrowed(s)
}

fn optional(s: &Option<String>) -> Option<Cow<'_, str>> {
    s.as_deref().map(Cow::Borrowed)
}

fn pairs(pairs: &[(String, String)]) -> Vec<(Cow<'_, str>, Cow<'_, str>)> {
    pairs.iter().map(|(k, v)| (text(k), text(v))).collect()
}

impl<'a> Iterator for AstEvents<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            match self.stack.pop()? {
                Step::Event(event) => return Some(event),
                Step::Block(block) => return Some(self.block(block)),
                Step::Blocks(mut iter) => {
                    if let Some(block) = iter.next() {
                        self.stack.push(Step::Blocks(iter));
                        return Some(self.block(block));
                    }
                }
                Step::Inlines(mut iter) => {
                    if let Some(inline) = iter.next() {
                        self.stack.push(Step::Inlines(iter));
                        return Some(self.inline(inline));
                    }
                }
                Step::Items(mut iter) => {
                    if let Some(item) = iter.next() {
                        self.stack.push(Step::Items(iter));
                        self.stack.push(Step::Event(Event::EndListItem));
                        self.stack.push(Step::Blocks(item.children.iter()));
                        if let Some(tag) = &item.tag {
                            self.stack.push(Step::Tag(tag));
                        }
                        return Some(Event::StartListItem {
                            bullet: text(&item.bullet),
                            counter: optional(&item.counter),
                            checkbox: item.checkbox,
                        });
                    }
                }
                Step::Tag(inlines) => {
                    return Some(self.open(
                        Event::StartItemTag,
                        Step::Inlines(inlines.iter()),
                        Event::EndItemTag,
                    ));
                }
                Step::Rows(mut iter) => {
                    if let Some(row) = iter.next() {
                        self.stack.push(Step::Rows(iter));
                        return Some(match row {
                            TableRow::Rule { text, .. } => Event::TableRule {
                                text: optional(text),
                            },
                            TableRow::Cells { cells, .. } => self.open(
                                Event::StartTableRow,
                                Step::Cells(cells.iter()),
                                Event::EndTableRow,
                            ),
                        });
                    }
                }
                Step::Cells(mut iter) => {
                    if let Some(cell) = iter.next() {
                        self.stack.push(Step::Cells(iter));
                        return Some(self.open(
                            Event::StartTableCell,
                            Step::Inlines(cell.inlines.iter()),
                            Event::EndTableCell,
                        ));
                    }
                }
                Step::Formulas(mut iter) => {
                    if let Some(value) = iter.next() {
                        self.stack.push(Step::Formulas(iter));
                        return Some(Event::TableFormula { value: text(value) });
                    }
                }
                Step::Keywords(mut iter) => {
                    if let Some(keyword) = iter.next() {
                        self.stack.push(Step::Keywords(iter));
                        return Some(match keyword {
                            AffiliatedKeyword::Caption { short, inlines, .. } => self.open(
                                Event::StartCaption {
                                    short: optional(short),
                                },
                                Step::Inlines(inlines.iter()),
                                Event::EndCaption,
                            ),
                            AffiliatedKeyword::Keyword {
                                key, option, value, ..
                            } => Event::AffiliatedKeyword {
                                key: text(key),
                                option: optional(option),
                                value: text(value),
                            },
                        });
                    }
                }
            }
        }
    }
}

impl<'a> AstEvents<'a> {
    fn open(&mut self, start: Event<'a>, contents: Step<'a>, end: Event<'a>) -> Event<'a> {
        self.stack.push(Step::Event(end));
        self.stack.push(contents);
        start
    }

    fn block(&mut self, block: &'a Block) -> Event<'a> {
        match block {
            Block::Paragraph { inlines, .. } => self.open(
                Event::StartParagraph,
                Step::Inlines(inlines.iter()),
                Event::EndParagraph,
            ),
            Block::Heading {
                level,
                todo,
                priority,
                commented,
                tags,
                inlines,
                ..
            } => self.open(
                Event::StartHeading {
                    level: *level,
                    todo: optional(todo),
                    priority: optional(priority),
                    commented: *commented,
                    tags: tags.iter().map(|t| text(t)).collect(),
                },
                Step::Inlines(inlines.iter()),
                Event::EndHeading,
            ),
            Block::Planning { entries, .. } => Event::Planning {
                entries: pairs(entries),
            },
            Block::PropertyDrawer { properties, .. } => Event::PropertyDrawer {
                properties: pairs(properties),
            },
            Block::Drawer { name, children, .. } => self.open(
                Event::StartDrawer { name: text(name) },
                Step::Blocks(children.iter()),
                Event::EndDrawer,
            ),
            Block::GreaterBlock {
                name,
                parameters,
                children,
                ..
            } => self.open(
                Event::StartGreaterBlock {
                    name: text(name),
                    parameters: optional(parameters),
                },
                Step::Blocks(children.iter()),
                Event::EndGreaterBlock,
            ),
            Block::DynamicBlock {
                arguments,
                children,
                ..
            } => self.open(
                Event::StartDynamicBlock {
                    arguments: text(arguments),
                },
                Step::Blocks(children.iter()),
                Event::EndDynamicBlock,
            ),
            Block::CodeBlock {
                language,
                header_args,
                content,
                ..
            } => Event::CodeBlock {
                language: optional(language),
                header_args: optional(header_args),
                content: text(content),
            },
            Block::Example {
                parameters,
                content,
                ..
            } => Event::Example {
                parameters: optional(parameters),
                content: text(content),
            },
            Block::RawBlock {
                format,
                parameters,
                content,
                ..
            } => Event::RawBlock {
                format: text(format),
                parameters: optional(parameters),
                content: text(content),
            },
            Block::CommentBlock {
                parameters,
                content,
                ..
            } => Event::CommentBlock {
                parameters: optional(parameters),
                content: text(content),
            },
            Block::Verse {
                parameters,
                inlines,
                ..
            } => self.open(
                Event::StartVerse {
                    parameters: optional(parameters),
                },
                Step::Inlines(inlines.iter()),
                Event::EndVerse,
            ),
            Block::FixedWidth { content, .. } => Event::FixedWidth(text(content)),
            Block::Comment { content, .. } => Event::Comment(text(content)),
            Block::LatexEnvironment { source, .. } => Event::LatexEnvironment(text(source)),
            Block::HorizontalRule { .. } => Event::HorizontalRule,
            Block::Keyword { key, value, .. } => Event::Keyword {
                key: text(key),
                value: text(value),
            },
            Block::CallLine { value, .. } => Event::CallLine(text(value)),
            Block::Clock { value, .. } => Event::Clock(text(value)),
            Block::DiarySexp { value, .. } => Event::DiarySexp(text(value)),
            Block::TableEl { source, .. } => Event::TableEl(text(source)),
            Block::List {
                kind,
                indent,
                items,
                ..
            } => self.open(
                Event::StartList {
                    kind: *kind,
                    indent: *indent,
                },
                Step::Items(items.iter()),
                Event::EndList,
            ),
            Block::Table { rows, formulas, .. } => {
                self.stack.push(Step::Event(Event::EndTable));
                self.stack.push(Step::Formulas(formulas.iter()));
                self.stack.push(Step::Rows(rows.iter()));
                Event::StartTable
            }
            Block::FootnoteDef {
                label, children, ..
            } => self.open(
                Event::StartBlockFootnoteDef { label: text(label) },
                Step::Blocks(children.iter()),
                Event::EndBlockFootnoteDef,
            ),
            Block::Affiliated {
                keywords, block, ..
            } => {
                self.stack.push(Step::Event(Event::EndAffiliated));
                self.stack.push(Step::Block(block));
                self.stack.push(Step::Keywords(keywords.iter()));
                Event::StartAffiliated
            }
        }
    }

    fn inline(&mut self, inline: &'a Inline) -> Event<'a> {
        let (start, children, end) = match inline {
            Inline::Bold(children, _) => (Event::StartBold, children, Event::EndBold),
            Inline::Italic(children, _) => (Event::StartItalic, children, Event::EndItalic),
            Inline::Underline(children, _) => {
                (Event::StartUnderline, children, Event::EndUnderline)
            }
            Inline::Strikethrough(children, _) => {
                (Event::StartStrikethrough, children, Event::EndStrikethrough)
            }
            Inline::Superscript {
                children, braced, ..
            } => (
                Event::StartSuperscript { braced: *braced },
                children,
                Event::EndSuperscript,
            ),
            Inline::Subscript {
                children, braced, ..
            } => (
                Event::StartSubscript { braced: *braced },
                children,
                Event::EndSubscript,
            ),
            Inline::Link {
                url,
                form,
                children,
                ..
            } => (
                Event::StartLink {
                    url: text(url),
                    form: *form,
                },
                children,
                Event::EndLink,
            ),
            Inline::FootnoteDefinition {
                label, children, ..
            } => (
                Event::StartFootnoteDefinition { label: text(label) },
                children,
                Event::EndFootnoteDefinition,
            ),
            Inline::RadioTarget { children, .. } => {
                (Event::StartRadioTarget, children, Event::EndRadioTarget)
            }
            Inline::Text { text: s, .. } => return Event::Text(text(s)),
            Inline::Code {
                content, verbatim, ..
            } => {
                return Event::InlineCode {
                    content: text(content),
                    verbatim: *verbatim,
                };
            }
            Inline::LineBreak { .. } => return Event::LineBreak,
            Inline::SoftBreak { .. } => return Event::SoftBreak,
            Inline::FootnoteRef { label, .. } => {
                return Event::FootnoteRef { label: text(label) };
            }
            Inline::MathInline {
                source, delimiter, ..
            } => {
                return Event::MathInline {
                    source: text(source),
                    delimiter: *delimiter,
                };
            }
            Inline::LatexMacro { source, .. } => return Event::LatexMacro(text(source)),
            Inline::Entity { name, braces, .. } => {
                return Event::Entity {
                    name: text(name),
                    braces: *braces,
                };
            }
            Inline::Timestamp {
                active, value, end, ..
            } => {
                return Event::Timestamp {
                    active: *active,
                    value: text(value),
                    end: optional(end),
                };
            }
            Inline::ExportSnippet { backend, value, .. } => {
                return Event::ExportSnippet {
                    backend: text(backend),
                    value: text(value),
                };
            }
            Inline::Macro {
                name, arguments, ..
            } => {
                return Event::Macro {
                    name: text(name),
                    arguments: optional(arguments),
                };
            }
            Inline::StatisticsCookie { value, .. } => {
                return Event::StatisticsCookie(text(value));
            }
            Inline::Target { value, .. } => return Event::Target(text(value)),
            Inline::Citation { style, body, .. } => {
                return Event::Citation {
                    style: optional(style),
                    body: text(body),
                };
            }
            Inline::SourceInline {
                language,
                header_args,
                source,
                ..
            } => {
                return Event::SourceInline {
                    language: text(language),
                    header_args: optional(header_args),
                    source: text(source),
                };
            }
            Inline::BabelCall { source, .. } => return Event::BabelCall(text(source)),
        };
        self.open(start, Step::Inlines(children.iter()), end)
    }
}
