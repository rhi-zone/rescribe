//! CommonMark as a stream of events, pulled lazily from pulldown-cmark.

use std::borrow::Cow;
#[cfg(feature = "reader-streaming")]
use std::collections::VecDeque;
#[cfg(feature = "reader-streaming")]
use std::ops::Range;

#[cfg(feature = "reader-streaming")]
use pulldown_cmark::{Event as Raw, Tag, TagEnd};

use crate::options::*;
#[cfg(feature = "reader-streaming")]
use crate::source::{self, Piece, Source, Target};

// ── Public event types ────────────────────────────────────────────────────────

/// An event produced while iterating over a CommonMark document.
///
/// Text borrows from the input unless resolving an escape or entity changed it.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'a> {
    // ── Document boundary ────────────────────────────────────────────────────
    StartDocument,
    EndDocument,

    // ── Block open/close ─────────────────────────────────────────────────────
    StartParagraph,
    EndParagraph,
    StartHeading {
        level: u8,
        style: HeadingStyle,
    },
    EndHeading {
        level: u8,
    },
    StartBlockquote,
    EndBlockquote,
    StartList {
        kind: ListKind,
        /// Tight lists have paragraph events too, though they are rendered
        /// without paragraph tags.
        tight: bool,
    },
    EndList,
    StartItem {
        /// The item's own number in an ordered list. `None` counts up from the
        /// list's start. The first item's value has no effect: that is the start.
        number: Option<ItemNumber>,
        /// `None` for items that are not GFM task-list items.
        #[cfg(feature = "task-lists")]
        checked: Option<bool>,
    },
    EndItem,

    // ── Table open/close (`tables` feature) ──────────────────────────────────
    #[cfg(feature = "tables")]
    StartTable {
        alignments: Vec<ColumnAlignment>,
    },
    #[cfg(feature = "tables")]
    EndTable,
    #[cfg(feature = "tables")]
    StartTableHead,
    #[cfg(feature = "tables")]
    EndTableHead,
    #[cfg(feature = "tables")]
    StartTableRow,
    #[cfg(feature = "tables")]
    EndTableRow,
    #[cfg(feature = "tables")]
    StartTableCell,
    #[cfg(feature = "tables")]
    EndTableCell,

    // ── Front matter (`frontmatter` feature) ─────────────────────────
    #[cfg(feature = "frontmatter")]
    FrontMatter {
        kind: FrontMatterKind,
        content: Cow<'a, str>,
    },

    /// A link reference definition, where it was in the input. Only one after the
    /// last block of a definition list's definition comes later: before the next
    /// block, or the end of a container around the list. If several have the same
    /// label, the first one counts.
    LinkDef {
        label: Cow<'a, str>,
        url: Cow<'a, str>,
        title: Option<Cow<'a, str>>,
    },

    // ── Inline open/close ────────────────────────────────────────────────────
    StartEmphasis {
        marker: EmphasisMarker,
    },
    EndEmphasis,
    StartStrong {
        marker: EmphasisMarker,
    },
    EndStrong,
    #[cfg(feature = "strikethrough")]
    StartStrikethrough {
        marker: StrikethroughMarker,
    },
    #[cfg(feature = "strikethrough")]
    EndStrikethrough,
    StartLink {
        url: Cow<'a, str>,
        title: Option<Cow<'a, str>>,
        kind: LinkKind<Cow<'a, str>>,
    },
    EndLink,
    /// The image description follows as inline events.
    StartImage {
        url: Cow<'a, str>,
        title: Option<Cow<'a, str>>,
        kind: LinkKind<Cow<'a, str>>,
    },
    EndImage,

    // ── Footnotes (`footnotes` feature) ──────────────────────────────────────
    /// A footnote definition (`[^label]: content`).
    #[cfg(feature = "footnotes")]
    StartFootnoteDefinition {
        label: Cow<'a, str>,
    },
    #[cfg(feature = "footnotes")]
    EndFootnoteDefinition,
    /// A reference to a footnote (`[^label]`).
    #[cfg(feature = "footnotes")]
    FootnoteReference {
        label: Cow<'a, str>,
    },

    // ── Definition lists (`definition-lists` feature) ───────────────────────
    #[cfg(feature = "definition-lists")]
    StartDefinitionList {
        tight: bool,
    },
    #[cfg(feature = "definition-lists")]
    EndDefinitionList,
    /// A term. Its definitions follow it.
    #[cfg(feature = "definition-lists")]
    StartDefinitionListTitle,
    #[cfg(feature = "definition-lists")]
    EndDefinitionListTitle,
    #[cfg(feature = "definition-lists")]
    StartDefinitionListDefinition,
    #[cfg(feature = "definition-lists")]
    EndDefinitionListDefinition,

    // ── Leaf events ──────────────────────────────────────────────────────────
    Text(Cow<'a, str>),
    /// Inline code span.
    Code(Cow<'a, str>),
    CodeBlock {
        /// The whole info string.
        language: Option<Cow<'a, str>>,
        content: Cow<'a, str>,
        style: CodeBlockStyle,
    },
    HtmlBlock(Cow<'a, str>),
    HtmlInline(Cow<'a, str>),
    SoftBreak,
    HardBreak {
        style: HardBreakStyle,
    },
    ThematicBreak {
        marker: ThematicBreakMarker,
    },
    /// Inline math (`$math$`, `math` feature).
    #[cfg(feature = "math")]
    InlineMath(Cow<'a, str>),
    /// Display math (`$$math$$`, `math` feature).
    #[cfg(feature = "math")]
    DisplayMath(Cow<'a, str>),
}

/// Type alias for events with `'static` lifetime (all `Cow` fields are owned).
pub type OwnedEvent = Event<'static>;

impl<'a> Event<'a> {
    /// Convert this event into an [`OwnedEvent`] by cloning any borrowed text.
    pub fn into_owned(self) -> OwnedEvent {
        match self {
            Event::StartDocument => Event::StartDocument,
            Event::EndDocument => Event::EndDocument,
            Event::StartParagraph => Event::StartParagraph,
            Event::EndParagraph => Event::EndParagraph,
            Event::StartHeading { level, style } => Event::StartHeading { level, style },
            Event::EndHeading { level } => Event::EndHeading { level },
            Event::StartBlockquote => Event::StartBlockquote,
            Event::EndBlockquote => Event::EndBlockquote,
            Event::StartList { kind, tight } => Event::StartList { kind, tight },
            Event::EndList => Event::EndList,
            #[cfg(feature = "task-lists")]
            Event::StartItem { number, checked } => Event::StartItem { number, checked },
            #[cfg(not(feature = "task-lists"))]
            Event::StartItem { number } => Event::StartItem { number },
            Event::EndItem => Event::EndItem,
            #[cfg(feature = "tables")]
            Event::StartTable { alignments } => Event::StartTable { alignments },
            #[cfg(feature = "tables")]
            Event::EndTable => Event::EndTable,
            #[cfg(feature = "tables")]
            Event::StartTableHead => Event::StartTableHead,
            #[cfg(feature = "tables")]
            Event::EndTableHead => Event::EndTableHead,
            #[cfg(feature = "tables")]
            Event::StartTableRow => Event::StartTableRow,
            #[cfg(feature = "tables")]
            Event::EndTableRow => Event::EndTableRow,
            #[cfg(feature = "tables")]
            Event::StartTableCell => Event::StartTableCell,
            #[cfg(feature = "tables")]
            Event::EndTableCell => Event::EndTableCell,
            #[cfg(feature = "frontmatter")]
            Event::FrontMatter { kind, content } => Event::FrontMatter {
                kind,
                content: own(content),
            },
            Event::LinkDef { label, url, title } => Event::LinkDef {
                label: own(label),
                url: own(url),
                title: title.map(own),
            },
            Event::StartEmphasis { marker } => Event::StartEmphasis { marker },
            Event::EndEmphasis => Event::EndEmphasis,
            Event::StartStrong { marker } => Event::StartStrong { marker },
            Event::EndStrong => Event::EndStrong,
            #[cfg(feature = "strikethrough")]
            Event::StartStrikethrough { marker } => Event::StartStrikethrough { marker },
            #[cfg(feature = "strikethrough")]
            Event::EndStrikethrough => Event::EndStrikethrough,
            Event::StartLink { url, title, kind } => Event::StartLink {
                url: own(url),
                title: title.map(own),
                kind: kind.map(own),
            },
            Event::EndLink => Event::EndLink,
            Event::StartImage { url, title, kind } => Event::StartImage {
                url: own(url),
                title: title.map(own),
                kind: kind.map(own),
            },
            Event::EndImage => Event::EndImage,
            Event::Text(cow) => Event::Text(own(cow)),
            Event::Code(cow) => Event::Code(own(cow)),
            Event::CodeBlock {
                language,
                content,
                style,
            } => Event::CodeBlock {
                style,
                language: language.map(own),
                content: own(content),
            },
            Event::HtmlBlock(cow) => Event::HtmlBlock(own(cow)),
            Event::HtmlInline(cow) => Event::HtmlInline(own(cow)),
            Event::SoftBreak => Event::SoftBreak,
            Event::HardBreak { style } => Event::HardBreak { style },
            Event::ThematicBreak { marker } => Event::ThematicBreak { marker },
            #[cfg(feature = "footnotes")]
            Event::StartFootnoteDefinition { label } => {
                Event::StartFootnoteDefinition { label: own(label) }
            }
            #[cfg(feature = "footnotes")]
            Event::EndFootnoteDefinition => Event::EndFootnoteDefinition,
            #[cfg(feature = "footnotes")]
            Event::FootnoteReference { label } => Event::FootnoteReference { label: own(label) },
            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionList { tight } => Event::StartDefinitionList { tight },
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionList => Event::EndDefinitionList,
            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionListTitle => Event::StartDefinitionListTitle,
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionListTitle => Event::EndDefinitionListTitle,
            #[cfg(feature = "definition-lists")]
            Event::StartDefinitionListDefinition => Event::StartDefinitionListDefinition,
            #[cfg(feature = "definition-lists")]
            Event::EndDefinitionListDefinition => Event::EndDefinitionListDefinition,
            #[cfg(feature = "math")]
            Event::InlineMath(cow) => Event::InlineMath(own(cow)),
            #[cfg(feature = "math")]
            Event::DisplayMath(cow) => Event::DisplayMath(own(cow)),
        }
    }
}

fn own(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

// ── Iterator ──────────────────────────────────────────────────────────────────

/// Iterator over the events of a CommonMark document.
///
/// Creating one runs pulldown-cmark's block pass over the whole input, because
/// a link definition at the end can change the first paragraph. Inlines are
/// parsed, and events made, as they are asked for.
///
/// `StartList` waits until the list is known to be tight or loose. The first
/// paragraph directly in one of its items settles that, so only a list without
/// any is held back in full.
#[cfg(feature = "reader-streaming")]
pub struct EventIter<'a> {
    source: Source<'a>,
    /// Events not yet returned. The last two may still change: text and code
    /// arrive in pieces, and a task marker after its item's start.
    queue: VecDeque<Queued<'a>>,
    /// Number of events returned, so that `open_lists` can refer to events by
    /// their position in the whole stream.
    returned: usize,
    /// Positions of the start events of open lists.
    open_lists: Vec<usize>,
    done: bool,
}

#[cfg(feature = "reader-streaming")]
struct Queued<'a> {
    event: Event<'a>,
    /// False for the start of a list of unknown tightness.
    settled: bool,
}

#[cfg(feature = "reader-streaming")]
impl<'a> EventIter<'a> {
    /// Create an iterator over the given CommonMark string.
    pub fn new(input: &'a str) -> Self {
        Self::with_extensions(input, Extensions::COMPILED)
    }

    /// Like [`EventIter::new`], recognizing only the given extensions.
    /// [`Extensions::missing`] tells which of them are not compiled in.
    pub fn with_extensions(input: &'a str, extensions: Extensions) -> Self {
        let mut queue = VecDeque::from([Queued {
            event: Event::StartDocument,
            settled: true,
        }]);
        #[cfg(feature = "frontmatter")]
        let input = match source::split_front_matter(input, extensions) {
            Some(fm) => {
                queue.push_back(Queued {
                    event: Event::FrontMatter {
                        kind: fm.kind,
                        content: fm.content,
                    },
                    settled: true,
                });
                &input[fm.end..]
            }
            None => input,
        };
        queue.reserve(8);
        EventIter {
            source: Source::new(input, extensions),
            queue,
            returned: 0,
            open_lists: Vec::new(),
            done: false,
        }
    }

    /// Invalid UTF-8 becomes U+FFFD. Events can't borrow the repaired text, so
    /// in that case alone they are all made up front.
    #[cfg(any(feature = "reader-ast", feature = "reader-batch"))]
    pub(crate) fn from_bytes(input: &'a [u8], extensions: Extensions) -> Self {
        match std::str::from_utf8(input) {
            Ok(text) => EventIter::with_extensions(text, extensions),
            Err(_) => EventIter {
                queue: EventIter::with_extensions(&String::from_utf8_lossy(input), extensions)
                    .map(|event| Queued {
                        event: event.into_owned(),
                        settled: true,
                    })
                    .collect(),
                done: true,
                ..EventIter::new("")
            },
        }
    }

    fn push(&mut self, event: Event<'a>) {
        self.queue.push_back(Queued {
            event,
            settled: true,
        });
    }

    fn push_list(&mut self, event: Event<'a>) {
        self.open_lists.push(self.returned + self.queue.len());
        self.queue.push_back(Queued {
            event,
            settled: false,
        });
    }

    fn settle_list(&mut self, is_tight: bool) {
        let queued = self
            .open_lists
            .last()
            .and_then(|at| self.queue.get_mut(at - self.returned));
        if let Some(queued) = queued {
            queued.settled = true;
            match &mut queued.event {
                Event::StartList { tight, .. } => *tight = is_tight,
                #[cfg(feature = "definition-lists")]
                Event::StartDefinitionList { tight } => *tight = is_tight,
                _ => {}
            }
        }
    }

    /// Queue the events for the next event of pulldown-cmark.
    fn pull(&mut self) {
        let Some((step, piece)) = self.source.next() else {
            self.push(Event::EndDocument);
            self.done = true;
            return;
        };
        if step.ends_paragraph.is_some() {
            self.push(Event::EndParagraph);
        }
        if let Some(tight) = step.tight {
            self.settle_list(tight);
        }
        if step.starts_paragraph {
            self.push(Event::StartParagraph);
        }
        let (event, range) = match piece {
            Piece::Event(event, range) => (event, range),
            Piece::LinkDef(def) => {
                return self.push(Event::LinkDef {
                    label: def.label.into(),
                    url: def.url.into(),
                    title: def.title.map(Cow::from),
                });
            }
        };
        match event {
            Raw::Start(tag) => self.start(tag, range),
            Raw::End(tag) => self.end(tag),
            Raw::Text(text) | Raw::Html(text) => self.content(text.into()),
            Raw::Code(text) => self.push(Event::Code(text.into())),
            Raw::InlineHtml(html) => self.push(Event::HtmlInline(html.into())),
            Raw::SoftBreak => self.push(Event::SoftBreak),
            Raw::HardBreak => self.push(Event::HardBreak {
                style: source::hard_break_style(self.source.text, range.start),
            }),
            Raw::Rule => self.push(Event::ThematicBreak {
                marker: source::thematic_break_marker(self.source.text, range.start),
            }),
            // A loose item's marker arrives inside its first paragraph.
            #[cfg(feature = "task-lists")]
            Raw::TaskListMarker(is_checked) => {
                for queued in self.queue.iter_mut().rev().take(2) {
                    if let Event::StartItem { checked, .. } = &mut queued.event {
                        *checked = Some(is_checked);
                        break;
                    }
                }
            }
            #[cfg(feature = "footnotes")]
            Raw::FootnoteReference(label) => self.push(Event::FootnoteReference {
                label: label.into(),
            }),
            #[cfg(feature = "math")]
            Raw::InlineMath(source) => self.push(Event::InlineMath(source.into())),
            #[cfg(feature = "math")]
            Raw::DisplayMath(source) => self.push(Event::DisplayMath(source.into())),
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'a>, range: Range<usize>) {
        let at = range.start;
        match tag {
            Tag::Paragraph => self.push(Event::StartParagraph),
            Tag::Heading { level, .. } => {
                let level = level as u8;
                self.push(Event::StartHeading {
                    level,
                    style: source::heading_style(self.source.text, range),
                });
            }
            Tag::BlockQuote(_) => self.push(Event::StartBlockquote),
            Tag::CodeBlock(kind) => {
                let (style, language) = source::code_block(self.source.text, at, kind);
                self.push(Event::CodeBlock {
                    language,
                    content: Cow::Borrowed(""),
                    style,
                });
            }
            Tag::HtmlBlock => self.push(Event::HtmlBlock(Cow::Borrowed(""))),
            Tag::List(first) => self.push_list(Event::StartList {
                kind: source::list_kind(self.source.text, at, first),
                tight: true,
            }),
            Tag::Item => self.push(Event::StartItem {
                number: source::item_number(self.source.text, at),
                #[cfg(feature = "task-lists")]
                checked: None,
            }),
            #[cfg(feature = "tables")]
            Tag::Table(alignments) => self.push(Event::StartTable {
                alignments: alignments.iter().map(source::column_alignment).collect(),
            }),
            // pulldown-cmark reports no row inside the head.
            #[cfg(feature = "tables")]
            Tag::TableHead => {
                self.push(Event::StartTableHead);
                self.push(Event::StartTableRow);
            }
            #[cfg(feature = "tables")]
            Tag::TableRow => self.push(Event::StartTableRow),
            #[cfg(feature = "tables")]
            Tag::TableCell => self.push(Event::StartTableCell),
            #[cfg(feature = "footnotes")]
            Tag::FootnoteDefinition(label) => self.push(Event::StartFootnoteDefinition {
                label: label.into(),
            }),
            #[cfg(feature = "definition-lists")]
            Tag::DefinitionList => self.push_list(Event::StartDefinitionList { tight: true }),
            #[cfg(feature = "definition-lists")]
            Tag::DefinitionListTitle => self.push(Event::StartDefinitionListTitle),
            #[cfg(feature = "definition-lists")]
            Tag::DefinitionListDefinition => self.push(Event::StartDefinitionListDefinition),
            Tag::Emphasis => self.push(Event::StartEmphasis {
                marker: source::emphasis_marker(self.source.text, at),
            }),
            Tag::Strong => self.push(Event::StartStrong {
                marker: source::emphasis_marker(self.source.text, at),
            }),
            #[cfg(feature = "strikethrough")]
            Tag::Strikethrough => self.push(Event::StartStrikethrough {
                marker: source::strikethrough_marker(self.source.text, at),
            }),
            Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            } => {
                let Target { url, title, kind } = source::target(link_type, dest_url, title, id);
                self.push(Event::StartLink { url, title, kind });
            }
            Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            } => {
                let Target { url, title, kind } = source::target(link_type, dest_url, title, id);
                self.push(Event::StartImage { url, title, kind });
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.push(Event::EndParagraph),
            TagEnd::Heading(level) => self.push(Event::EndHeading { level: level as u8 }),
            TagEnd::BlockQuote(_) => self.push(Event::EndBlockquote),
            TagEnd::CodeBlock | TagEnd::HtmlBlock => {
                if let Some(Queued {
                    event: Event::CodeBlock { content, .. } | Event::HtmlBlock(content),
                    ..
                }) = self.queue.back_mut()
                    && !content.is_empty()
                    && !content.ends_with('\n')
                {
                    content.to_mut().push('\n');
                }
            }
            TagEnd::List(_) => {
                self.open_lists.pop();
                self.push(Event::EndList);
            }
            TagEnd::Item => self.push(Event::EndItem),
            #[cfg(feature = "tables")]
            TagEnd::Table => self.push(Event::EndTable),
            #[cfg(feature = "tables")]
            TagEnd::TableHead => {
                self.push(Event::EndTableRow);
                self.push(Event::EndTableHead);
            }
            #[cfg(feature = "tables")]
            TagEnd::TableRow => self.push(Event::EndTableRow),
            #[cfg(feature = "tables")]
            TagEnd::TableCell => self.push(Event::EndTableCell),
            #[cfg(feature = "footnotes")]
            TagEnd::FootnoteDefinition => self.push(Event::EndFootnoteDefinition),
            #[cfg(feature = "definition-lists")]
            TagEnd::DefinitionList => {
                self.open_lists.pop();
                self.push(Event::EndDefinitionList);
            }
            #[cfg(feature = "definition-lists")]
            TagEnd::DefinitionListTitle => self.push(Event::EndDefinitionListTitle),
            #[cfg(feature = "definition-lists")]
            TagEnd::DefinitionListDefinition => self.push(Event::EndDefinitionListDefinition),
            TagEnd::Emphasis => self.push(Event::EndEmphasis),
            TagEnd::Strong => self.push(Event::EndStrong),
            #[cfg(feature = "strikethrough")]
            TagEnd::Strikethrough => self.push(Event::EndStrikethrough),
            TagEnd::Link => self.push(Event::EndLink),
            TagEnd::Image => self.push(Event::EndImage),
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }

    /// Text or HTML, which continues a code block, HTML block or run of text if
    /// one was queued last.
    fn content(&mut self, content: Cow<'a, str>) {
        match self.queue.back_mut() {
            Some(Queued {
                event:
                    Event::Text(run) | Event::CodeBlock { content: run, .. } | Event::HtmlBlock(run),
                ..
            }) => append(self.source.text, run, content),
            _ => self.push(Event::Text(content)),
        }
    }
}

/// Append `next` to `run`, still borrowing if they are adjacent in `text`.
#[cfg(feature = "reader-streaming")]
fn append<'a>(text: &'a str, run: &mut Cow<'a, str>, next: Cow<'a, str>) {
    if run.is_empty() {
        *run = next;
        return;
    }
    let offset = |part: &str| (part.as_ptr() as usize).wrapping_sub(text.as_ptr() as usize);
    if let (Cow::Borrowed(a), Cow::Borrowed(b)) = (&*run, &next) {
        let (start, middle) = (offset(a), offset(b));
        if start.wrapping_add(a.len()) == middle
            && let Some(joined) = text.get(start..middle.saturating_add(b.len()))
        {
            *run = Cow::Borrowed(joined);
            return;
        }
    }
    run.to_mut().push_str(&next);
}

#[cfg(feature = "reader-streaming")]
impl<'a> Iterator for EventIter<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done && !(self.queue.len() > 2 && self.queue[0].settled) {
            self.pull();
        }
        self.returned += 1;
        self.queue.pop_front().map(|q| q.event)
    }
}

/// Return an event iterator over a CommonMark byte slice, or `None` if it is
/// not valid UTF-8. [`rescribe_format_api::Events::events`] replaces invalid
/// bytes instead.
#[cfg(feature = "reader-streaming")]
pub fn events(input: &[u8]) -> Option<EventIter<'_>> {
    events_with(input, Extensions::COMPILED)
}

/// Like [`events()`], recognizing only the given extensions.
/// [`Extensions::missing`] tells which of them are not compiled in.
#[cfg(feature = "reader-streaming")]
pub fn events_with(input: &[u8], extensions: Extensions) -> Option<EventIter<'_>> {
    let text = std::str::from_utf8(input).ok()?;
    Some(EventIter::with_extensions(text, extensions))
}

/// Return an event iterator over a CommonMark `&str`.
#[cfg(feature = "reader-streaming")]
pub fn events_str(input: &str) -> EventIter<'_> {
    EventIter::new(input)
}

#[cfg(all(test, feature = "reader-batch"))]
mod tests {
    use super::*;

    fn collect(input: &str) -> Vec<Event<'static>> {
        events_str(input).map(|e| e.into_owned()).collect()
    }

    #[test]
    fn test_events_paragraph() {
        let evs = collect("Hello\n");
        assert!(evs.iter().any(|e| matches!(e, Event::StartDocument)));
        assert!(evs.iter().any(|e| matches!(e, Event::StartParagraph)));
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::Text(t) if t == "Hello"))
        );
        assert!(evs.iter().any(|e| matches!(e, Event::EndParagraph)));
        assert!(evs.iter().any(|e| matches!(e, Event::EndDocument)));
    }

    #[test]
    fn test_events_heading() {
        let evs = collect("# Hello\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::StartHeading { level: 1, .. }))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::Text(t) if t == "Hello"))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::EndHeading { level: 1 }))
        );
    }

    #[test]
    fn test_events_code_block() {
        let evs = collect("```rust\nfn main() {}\n```\n");
        assert!(evs.iter().any(|e| matches!(
            e,
            Event::CodeBlock { language: Some(lang), content, .. }
            if lang == "rust" && content == "fn main() {}\n"
        )));
    }

    #[test]
    fn test_events_link() {
        let evs = collect("[text](https://example.com)\n");
        assert!(evs.iter().any(|e| matches!(
            e,
            Event::StartLink { url, .. } if url == "https://example.com"
        )));
        assert!(evs.iter().any(|e| matches!(e, Event::EndLink)));
    }

    #[test]
    fn test_events_image() {
        let evs = collect("![alt text](img.png)\n");
        assert!(matches!(
            &evs[2..5],
            [Event::StartImage { url, .. }, Event::Text(alt), Event::EndImage]
            if url == "img.png" && alt == "alt text"
        ));
    }

    #[test]
    fn test_events_emphasis_strong() {
        let evs = collect("*em* and **strong**\n");
        assert!(evs.iter().any(|e| matches!(e, Event::StartEmphasis { .. })));
        assert!(evs.iter().any(|e| matches!(e, Event::StartStrong { .. })));
    }

    #[test]
    #[cfg(feature = "strikethrough")]
    fn test_events_strikethrough() {
        let evs = collect("~~deleted~~\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::StartStrikethrough { .. }))
        );
        assert!(evs.iter().any(|e| matches!(e, Event::EndStrikethrough)));
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn test_events_frontmatter() {
        let evs = collect("---\ntitle: X\n---\n\nbody\n");
        assert!(evs.iter().any(|e| matches!(
            e,
            Event::FrontMatter { kind: FrontMatterKind::Yaml, content }
            if content.trim() == "title: X"
        )));
    }

    #[test]
    #[cfg(feature = "tables")]
    fn test_events_table() {
        let evs = collect("| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(evs.iter().any(|e| matches!(e, Event::StartTable { .. })));
        assert!(evs.iter().any(|e| matches!(e, Event::StartTableHead)));
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, Event::StartTableCell))
                .count(),
            4
        );
    }

    #[test]
    #[cfg(feature = "task-lists")]
    fn test_events_task_list() {
        let evs = collect("- [ ] todo\n- [x] done\n");
        let checked: Vec<_> = evs
            .iter()
            .filter_map(|e| match e {
                Event::StartItem { checked, .. } => Some(*checked),
                _ => None,
            })
            .collect();
        assert_eq!(checked, vec![Some(false), Some(true)]);
    }

    #[test]
    #[cfg(feature = "footnotes")]
    fn test_events_footnote() {
        let evs = collect("Text.[^1]\n\n[^1]: A note.\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::FootnoteReference { label } if label == "1"))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::StartFootnoteDefinition { label } if label == "1"))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::EndFootnoteDefinition))
        );
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_events_definition_list() {
        let evs = collect("apple\n:   red fruit\n\norange\n:   orange fruit\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::StartDefinitionList { .. }))
        );
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, Event::StartDefinitionListTitle))
                .count(),
            2
        );
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, Event::StartDefinitionListDefinition))
                .count(),
            2
        );
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_events_inline_math() {
        let evs = collect("$x plus y$\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::InlineMath(s) if s == "x plus y"))
        );
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_events_display_math() {
        let evs = collect("$$x plus y$$\n");
        assert!(
            evs.iter()
                .any(|e| matches!(e, Event::DisplayMath(s) if s == "x plus y"))
        );
    }

    #[test]
    fn test_events_thematic_break() {
        let evs = collect("---\n");
        assert!(evs.iter().any(|e| matches!(e, Event::ThematicBreak { .. })));
    }

    #[test]
    fn test_events_list() {
        let evs = collect("- one\n- two\n");
        assert!(evs.iter().any(|e| matches!(
            e,
            Event::StartList {
                kind: ListKind::Unordered { marker: '-' },
                ..
            }
        )));
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, Event::StartItem { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn test_events_ordered_list() {
        let evs = collect("1. first\n2. second\n");
        assert!(evs.iter().any(|e| matches!(
            e,
            Event::StartList {
                kind: ListKind::Ordered { start: 1, .. },
                ..
            }
        )));
    }

    #[test]
    fn test_events_html_block() {
        let evs = collect("<div>\ncontent\n</div>\n");
        assert!(evs.iter().any(|e| matches!(e, Event::HtmlBlock(_))));
    }

    #[test]
    fn test_events_inline_html() {
        let evs = collect("text <em>inline</em>\n");
        assert!(evs.iter().any(|e| matches!(e, Event::HtmlInline(_))));
    }

    #[test]
    fn test_events_invalid_utf8() {
        assert!(events(b"\xff\xfe").is_none());
    }

    #[test]
    fn test_start_end_document_bookend() {
        let evs = collect("");
        assert_eq!(evs.first(), Some(&Event::StartDocument));
        assert_eq!(evs.last(), Some(&Event::EndDocument));
    }

    #[test]
    fn test_batch_collects() {
        use crate::batch::StreamingParser;

        // Collect via events() directly.
        let direct: Vec<OwnedEvent> = events_str("# Hello\n\nA paragraph.\n")
            .map(|e| e.into_owned())
            .collect();

        // Collect via StreamingParser fed in two chunks.
        let mut collected = Vec::new();
        let mut p = StreamingParser::new(|ev: OwnedEvent| collected.push(ev));
        p.feed(b"# Hello\n\n");
        p.feed(b"A paragraph.\n");
        p.finish();

        assert_eq!(direct, collected);
    }

    #[test]
    fn list_tightness_is_known_at_the_start() {
        let tight = |input: &str| {
            collect(input)
                .iter()
                .find_map(|e| match e {
                    Event::StartList { tight, .. } => Some(*tight),
                    _ => None,
                })
                .unwrap()
        };
        assert!(tight("- a\n- b\n"));
        assert!(!tight("- a\n\n- b\n"));
        assert!(tight("- # a\n- # b\n"));
        assert!(!tight("- # a\n\n- # b\n"));
    }

    #[test]
    fn text_borrows_from_the_input() {
        for event in events_str("a [b] c\n\n    d\n\n    e\n") {
            match event {
                Event::Text(text) => {
                    assert_eq!(text, "a [b] c");
                    assert!(matches!(text, Cow::Borrowed(_)));
                }
                Event::CodeBlock { content, .. } => assert_eq!(content, "d\n\ne\n"),
                _ => {}
            }
        }
    }

    #[test]
    fn html_block_is_one_event() {
        let evs = collect("  <div>\r\na\r\n</div>");
        assert_eq!(evs[1], Event::HtmlBlock("  <div>\na\n</div>\n".into()));
        assert_eq!(evs.len(), 3);
    }
}
