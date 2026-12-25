//! Events: the pull parser, and the events of an AST.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::ast::*;
use crate::parse::{Decoded, LineScanner, Machine};
use crate::sink::{EventSink, Push};

/// A streaming event from a man page. The fields are those of the [`Block`] or
/// [`Inline`] of the same name.
#[derive(Debug, Clone, PartialEq)]
pub enum ManEvent<'a> {
    StartDocument,
    EndDocument,
    /// The `.TH` line. Sent where it occurs, and not at all if there is none.
    Metadata {
        title: Option<Cow<'a, str>>,
        section: Option<Cow<'a, str>>,
        date: Option<Cow<'a, str>>,
        source: Option<Cow<'a, str>>,
        manual: Option<Cow<'a, str>>,
        extra: Vec<Cow<'a, str>>,
    },

    StartHeading {
        level: u8,
    },
    EndHeading,
    StartParagraph {
        form: ParagraphForm,
        indent: Option<Cow<'a, str>>,
    },
    EndParagraph,
    StartIndentedParagraph {
        indent: Option<Cow<'a, str>>,
    },
    EndIndentedParagraph,
    StartCodeBlock,
    EndCodeBlock,
    StartExampleBlock,
    EndExampleBlock,
    StartInset {
        indent: Option<Cow<'a, str>>,
    },
    EndInset,
    StartList {
        ordered: bool,
    },
    EndList,
    StartListItem {
        marker: Cow<'a, str>,
        indent: Option<Cow<'a, str>>,
    },
    EndListItem,
    StartDefinitionList,
    EndDefinitionList,
    /// Followed by the terms, then the blocks of the description.
    StartDefinitionItem {
        form: TagForm,
        indent: Option<Cow<'a, str>>,
    },
    EndDefinitionItem,
    StartDefinitionTerm,
    EndDefinitionTerm,
    StartSynopsis,
    EndSynopsis,
    VerticalSpace {
        distance: Option<Cow<'a, str>>,
    },
    HorizontalRule,
    Comment {
        text: Cow<'a, str>,
        hint: bool,
    },
    RawBlock {
        source: Cow<'a, str>,
    },

    Text(Cow<'a, str>),
    Escape {
        source: Cow<'a, str>,
        text: Cow<'a, str>,
    },
    Code(Cow<'a, str>),
    StartBold,
    EndBold,
    StartItalic,
    EndItalic,
    StartSuperscript,
    EndSuperscript,
    StartSubscript,
    EndSubscript,
    StartLink {
        form: LinkForm,
        url: Cow<'a, str>,
    },
    /// The last thing in a link, if it's there.
    StartTrailing,
    EndTrailing,
    EndLink,
    StartMacro {
        name: InlineMacro,
    },
    StartMacroArg,
    EndMacroArg,
    EndMacro,
    SoftBreak,
    LineBreak,
    LineJoin,
    InlineComment {
        text: Cow<'a, str>,
        own_line: bool,
    },
    RawInline {
        source: Cow<'a, str>,
    },
}

/// An event that borrows nothing.
pub type OwnedManEvent = ManEvent<'static>;

fn own(s: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(s.into_owned())
}

impl ManEvent<'_> {
    pub fn into_owned(self) -> OwnedManEvent {
        use ManEvent::*;
        match self {
            Metadata {
                title,
                section,
                date,
                source,
                manual,
                extra,
            } => Metadata {
                title: title.map(own),
                section: section.map(own),
                date: date.map(own),
                source: source.map(own),
                manual: manual.map(own),
                extra: extra.into_iter().map(own).collect(),
            },
            StartParagraph { form, indent } => StartParagraph {
                form,
                indent: indent.map(own),
            },
            StartIndentedParagraph { indent } => StartIndentedParagraph {
                indent: indent.map(own),
            },
            StartInset { indent } => StartInset {
                indent: indent.map(own),
            },
            StartListItem { marker, indent } => StartListItem {
                marker: own(marker),
                indent: indent.map(own),
            },
            StartDefinitionItem { form, indent } => StartDefinitionItem {
                form,
                indent: indent.map(own),
            },
            VerticalSpace { distance } => VerticalSpace {
                distance: distance.map(own),
            },
            Comment { text, hint } => Comment {
                text: own(text),
                hint,
            },
            RawBlock { source } => RawBlock {
                source: own(source),
            },
            Text(text) => Text(own(text)),
            Escape { source, text } => Escape {
                source: own(source),
                text: own(text),
            },
            Code(text) => Code(own(text)),
            StartLink { form, url } => StartLink {
                form,
                url: own(url),
            },
            InlineComment { text, own_line } => InlineComment {
                text: own(text),
                own_line,
            },
            RawInline { source } => RawInline {
                source: own(source),
            },
            StartDocument => StartDocument,
            EndDocument => EndDocument,
            StartHeading { level } => StartHeading { level },
            EndHeading => EndHeading,
            EndParagraph => EndParagraph,
            EndIndentedParagraph => EndIndentedParagraph,
            StartCodeBlock => StartCodeBlock,
            EndCodeBlock => EndCodeBlock,
            StartExampleBlock => StartExampleBlock,
            EndExampleBlock => EndExampleBlock,
            EndInset => EndInset,
            StartList { ordered } => StartList { ordered },
            EndList => EndList,
            EndListItem => EndListItem,
            StartDefinitionList => StartDefinitionList,
            EndDefinitionList => EndDefinitionList,
            EndDefinitionItem => EndDefinitionItem,
            StartDefinitionTerm => StartDefinitionTerm,
            EndDefinitionTerm => EndDefinitionTerm,
            StartSynopsis => StartSynopsis,
            EndSynopsis => EndSynopsis,
            HorizontalRule => HorizontalRule,
            StartBold => StartBold,
            EndBold => EndBold,
            StartItalic => StartItalic,
            EndItalic => EndItalic,
            StartSuperscript => StartSuperscript,
            EndSuperscript => EndSuperscript,
            StartSubscript => StartSubscript,
            EndSubscript => EndSubscript,
            StartTrailing => StartTrailing,
            EndTrailing => EndTrailing,
            EndLink => EndLink,
            StartMacro { name } => StartMacro { name },
            StartMacroArg => StartMacroArg,
            EndMacroArg => EndMacroArg,
            EndMacro => EndMacro,
            SoftBreak => SoftBreak,
            LineBreak => LineBreak,
            LineJoin => LineJoin,
        }
    }
}

// ── Pull parser ───────────────────────────────────────────────────────────────

/// Pull parser over input in memory. Holds the open constructs and the events
/// of the current input line.
pub struct EventIter<'a> {
    input: &'a [u8],
    lines: LineScanner,
    machine: Machine,
    queue: Queue<'a>,
    finished: bool,
}

#[derive(Default)]
struct Queue<'a>(VecDeque<ManEvent<'a>>);

impl<'a> Push<'a> for &mut Queue<'a> {
    fn push(&mut self, event: ManEvent<'a>) {
        self.0.push_back(event);
    }
}

/// Takes events that borrow from a line that had to be decoded.
struct Owning<'q, 'a>(&'q mut Queue<'a>);

impl<'l> Push<'l> for Owning<'_, '_> {
    fn push(&mut self, event: ManEvent<'l>) {
        self.0.0.push_back(event.into_owned());
    }
}

/// Iterate over the events of a man page.
pub fn events(input: &[u8]) -> EventIter<'_> {
    let mut queue = Queue::default();
    queue.0.push_back(ManEvent::StartDocument);
    EventIter {
        input,
        lines: LineScanner::default(),
        machine: Machine::default(),
        queue,
        finished: false,
    }
}

impl EventIter<'_> {
    /// The diagnostics for the input read so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.machine.diagnostics
    }
}

impl<'a> Iterator for EventIter<'a> {
    type Item = ManEvent<'a>;

    fn next(&mut self) -> Option<ManEvent<'a>> {
        loop {
            if let Some(event) = self.queue.0.pop_front() {
                return Some(event);
            }
            if self.finished {
                return None;
            }
            if let Some(range) = self.lines.next_line(self.input, true) {
                let start = range.start;
                match Decoded::new(&self.input[range]) {
                    Decoded::Utf8(text) => {
                        self.machine
                            .line(text, start, &[], &mut EventSink(&mut self.queue));
                    }
                    Decoded::Latin1(text, map) => {
                        self.machine.line(
                            &text,
                            start,
                            &map,
                            &mut EventSink(Owning(&mut self.queue)),
                        );
                    }
                }
            } else {
                self.finished = true;
                self.machine.finish(&mut EventSink(&mut self.queue));
                self.queue.0.push_back(ManEvent::EndDocument);
            }
        }
    }
}

// ── Events from the AST ───────────────────────────────────────────────────────

/// Call `f` with the events of `doc`, the same as parsing would produce.
pub(crate) fn walk<'a>(doc: &'a ManDoc, f: &mut impl FnMut(ManEvent<'a>)) {
    let header = doc.has_header().then(|| {
        let field = |s: &'a Option<String>| s.as_deref().map(Cow::Borrowed);
        ManEvent::Metadata {
            title: field(&doc.title),
            section: field(&doc.section),
            date: field(&doc.date),
            source: field(&doc.source),
            manual: field(&doc.manual),
            extra: doc.extra.iter().map(|s| s.as_str().into()).collect(),
        }
    });
    let (before, after) = doc.blocks.split_at(if header.is_some() {
        doc.header_index.min(doc.blocks.len())
    } else {
        0
    });
    f(ManEvent::StartDocument);
    walk_blocks(before, f);
    if let Some(header) = header {
        f(header);
    }
    walk_blocks(after, f);
    f(ManEvent::EndDocument);
}

fn walk_blocks<'a>(blocks: &'a [Block], f: &mut impl FnMut(ManEvent<'a>)) {
    let arg = |s: &'a Option<String>| s.as_deref().map(Cow::Borrowed);
    for block in blocks {
        match block {
            Block::Heading { level, inlines, .. } => {
                f(ManEvent::StartHeading { level: *level });
                walk_inlines(inlines, f);
                f(ManEvent::EndHeading);
            }
            Block::Paragraph {
                form,
                indent,
                inlines,
                ..
            } => {
                f(ManEvent::StartParagraph {
                    form: *form,
                    indent: arg(indent),
                });
                walk_inlines(inlines, f);
                f(ManEvent::EndParagraph);
            }
            Block::IndentedParagraph {
                indent, inlines, ..
            } => {
                f(ManEvent::StartIndentedParagraph {
                    indent: arg(indent),
                });
                walk_inlines(inlines, f);
                f(ManEvent::EndIndentedParagraph);
            }
            Block::CodeBlock { inlines, .. } => {
                f(ManEvent::StartCodeBlock);
                walk_inlines(inlines, f);
                f(ManEvent::EndCodeBlock);
            }
            Block::ExampleBlock { inlines, .. } => {
                f(ManEvent::StartExampleBlock);
                walk_inlines(inlines, f);
                f(ManEvent::EndExampleBlock);
            }
            Block::Synopsis { inlines, .. } => {
                f(ManEvent::StartSynopsis);
                walk_inlines(inlines, f);
                f(ManEvent::EndSynopsis);
            }
            Block::Inset { indent, blocks, .. } => {
                f(ManEvent::StartInset {
                    indent: arg(indent),
                });
                walk_blocks(blocks, f);
                f(ManEvent::EndInset);
            }
            Block::List { ordered, items, .. } => {
                f(ManEvent::StartList { ordered: *ordered });
                for item in items {
                    f(ManEvent::StartListItem {
                        marker: item.marker.as_str().into(),
                        indent: arg(&item.indent),
                    });
                    walk_blocks(&item.blocks, f);
                    f(ManEvent::EndListItem);
                }
                f(ManEvent::EndList);
            }
            Block::DefinitionList { items, .. } => {
                f(ManEvent::StartDefinitionList);
                for item in items {
                    f(ManEvent::StartDefinitionItem {
                        form: item.form,
                        indent: arg(&item.indent),
                    });
                    for term in &item.terms {
                        f(ManEvent::StartDefinitionTerm);
                        walk_inlines(&term.inlines, f);
                        f(ManEvent::EndDefinitionTerm);
                    }
                    walk_blocks(&item.blocks, f);
                    f(ManEvent::EndDefinitionItem);
                }
                f(ManEvent::EndDefinitionList);
            }
            Block::VerticalSpace { distance, .. } => f(ManEvent::VerticalSpace {
                distance: arg(distance),
            }),
            Block::HorizontalRule { .. } => f(ManEvent::HorizontalRule),
            Block::Comment { text, hint, .. } => f(ManEvent::Comment {
                text: text.as_str().into(),
                hint: *hint,
            }),
            Block::Raw { source, .. } => f(ManEvent::RawBlock {
                source: source.as_str().into(),
            }),
        }
    }
}

fn walk_inlines<'a>(inlines: &'a [Inline], f: &mut impl FnMut(ManEvent<'a>)) {
    for inline in inlines {
        match inline {
            Inline::Text(text, _) => f(ManEvent::Text(text.as_str().into())),
            Inline::Code(text, _) => f(ManEvent::Code(text.as_str().into())),
            Inline::Escape { source, text, .. } => f(ManEvent::Escape {
                source: source.as_str().into(),
                text: text.as_str().into(),
            }),
            Inline::Bold(children, _) => {
                f(ManEvent::StartBold);
                walk_inlines(children, f);
                f(ManEvent::EndBold);
            }
            Inline::Italic(children, _) => {
                f(ManEvent::StartItalic);
                walk_inlines(children, f);
                f(ManEvent::EndItalic);
            }
            Inline::Superscript(children, _) => {
                f(ManEvent::StartSuperscript);
                walk_inlines(children, f);
                f(ManEvent::EndSuperscript);
            }
            Inline::Subscript(children, _) => {
                f(ManEvent::StartSubscript);
                walk_inlines(children, f);
                f(ManEvent::EndSubscript);
            }
            Inline::Link {
                form,
                url,
                children,
                trailing,
                ..
            } => {
                f(ManEvent::StartLink {
                    form: *form,
                    url: url.as_str().into(),
                });
                walk_inlines(children, f);
                if !trailing.is_empty() {
                    f(ManEvent::StartTrailing);
                    walk_inlines(trailing, f);
                    f(ManEvent::EndTrailing);
                }
                f(ManEvent::EndLink);
            }
            Inline::Macro { name, args, .. } => {
                f(ManEvent::StartMacro { name: *name });
                for arg in args {
                    f(ManEvent::StartMacroArg);
                    walk_inlines(arg, f);
                    f(ManEvent::EndMacroArg);
                }
                f(ManEvent::EndMacro);
            }
            Inline::SoftBreak(_) => f(ManEvent::SoftBreak),
            Inline::LineBreak(_) => f(ManEvent::LineBreak),
            Inline::LineJoin(_) => f(ManEvent::LineJoin),
            Inline::Comment { text, own_line, .. } => f(ManEvent::InlineComment {
                text: text.as_str().into(),
                own_line: *own_line,
            }),
            Inline::Raw { source, .. } => f(ManEvent::RawInline {
                source: source.as_str().into(),
            }),
        }
    }
}
