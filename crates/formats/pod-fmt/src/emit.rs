//! Tree writer: feeds the tree's events to the streaming [`Writer`].

use std::borrow::Cow;
use std::slice::Iter;

use crate::ast::{Block, DefinitionItem, Inline, ListItem, PodDoc};
use crate::charset::Charset;
use crate::events::Event;
use crate::writer::Writer;

pub(crate) fn build(doc: &PodDoc) -> Vec<u8> {
    finished_writer(doc).finish()
}

/// Like [`build`], with the `=encoding` declarations that had to be left out or
/// replaced.
#[cfg(feature = "rescribe")]
pub(crate) fn build_reporting(doc: &PodDoc) -> (Vec<u8>, Vec<String>) {
    let mut writer = finished_writer(doc);
    let changed = writer.take_changed_encodings();
    (writer.finish(), changed)
}

/// A writer that has written the document, all but the end.
fn finished_writer(doc: &PodDoc) -> Writer<Vec<u8>> {
    let writer = write(doc, Writer::new(Vec::new()));
    if writer.error().is_none() {
        return writer;
    }
    // Either there is code before the declaration, or literal text that the
    // declared encoding can't hold.
    let charset = early_code_charset(doc);
    let writer = write(doc, Writer::new(Vec::new()).code_charset(charset));
    if writer.error().is_none() {
        return writer;
    }
    write(doc, Writer::new(Vec::new()).force_utf8())
}

fn write(doc: &PodDoc, mut writer: Writer<Vec<u8>>) -> Writer<Vec<u8>> {
    let mut walk = Walk::new(doc);
    while let Some(event) = walk.next() {
        writer.write_event(event);
    }
    writer
}

/// The charset for code before the first `=encoding`: the CP-1252 that a parser
/// takes such code for, which gives back the bytes it was read from, or else
/// UTF-8.
fn early_code_charset(doc: &PodDoc) -> Charset {
    let mut code = String::new();
    let mut in_code = false;
    let mut walk = Walk::new(doc);
    while let Some(event) = walk.next() {
        match event {
            Event::StartNonPod => in_code = true,
            Event::EndNonPod => {
                in_code = false;
                code.push('\n');
            }
            Event::Literal(s) if in_code => code.push_str(&s),
            Event::Encoding { .. } => break,
            _ => {}
        }
    }
    let cp1252 = Charset::cp1252();
    let (bytes, lossy) = cp1252.encode(&code);
    if lossy || Charset::detect(&bytes).is_some_and(Charset::is_utf8) {
        Charset::Utf8
    } else {
        cp1252
    }
}

struct Walk<'a> {
    stack: Vec<Step<'a>>,
}

enum Step<'a> {
    Blocks(Iter<'a, Block>),
    Inlines(Iter<'a, Inline>),
    Items(Iter<'a, ListItem>),
    Definitions(Iter<'a, DefinitionItem>),
    Description(&'a [Block]),
    Literal(&'a str),
    End(Event<'a>),
}

fn borrow(s: &str) -> Cow<'_, str> {
    Cow::Borrowed(s)
}

impl<'a> Walk<'a> {
    fn new(doc: &'a PodDoc) -> Self {
        Walk {
            stack: vec![Step::Blocks(doc.blocks.iter())],
        }
    }

    fn enter(&mut self, content: Step<'a>, end: Event<'a>) {
        self.stack.push(Step::End(end));
        self.stack.push(content);
    }

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            match self.stack.last_mut()? {
                Step::Blocks(blocks) => {
                    if let Some(block) = blocks.next() {
                        return Some(self.block(block));
                    }
                    self.stack.pop();
                }
                Step::Inlines(inlines) => {
                    if let Some(inline) = inlines.next() {
                        return Some(self.inline(inline));
                    }
                    self.stack.pop();
                }
                Step::Items(items) => {
                    if let Some(item) = items.next() {
                        self.enter(Step::Blocks(item.blocks.iter()), Event::EndListItem);
                        return Some(Event::StartListItem {
                            marker: borrow(&item.marker),
                            inline: item.inline
                                && matches!(item.blocks.first(), Some(Block::Paragraph { .. })),
                        });
                    }
                    self.stack.pop();
                }
                Step::Definitions(items) => {
                    if let Some(item) = items.next() {
                        self.stack.push(Step::Description(&item.desc));
                        self.enter(Step::Inlines(item.term.iter()), Event::EndDefinitionTerm);
                        return Some(Event::StartDefinitionTerm);
                    }
                    self.stack.pop();
                }
                Step::Description(blocks) => {
                    let blocks = blocks.iter();
                    self.stack.pop();
                    self.enter(Step::Blocks(blocks), Event::EndDefinitionDesc);
                    return Some(Event::StartDefinitionDesc);
                }
                Step::Literal(s) => {
                    let literal = Event::Literal(borrow(s));
                    self.stack.pop();
                    return Some(literal);
                }
                Step::End(_) => {
                    if let Some(Step::End(event)) = self.stack.pop() {
                        return Some(event);
                    }
                }
            }
        }
    }

    fn block(&mut self, block: &'a Block) -> Event<'a> {
        match block {
            Block::Heading { level, inlines, .. } => {
                self.enter(Step::Inlines(inlines.iter()), Event::EndHeading);
                Event::StartHeading { level: *level }
            }
            Block::Paragraph { inlines, .. } => {
                self.enter(Step::Inlines(inlines.iter()), Event::EndParagraph);
                Event::StartParagraph
            }
            Block::List {
                ordered,
                indent,
                items,
                ..
            } => {
                self.enter(Step::Items(items.iter()), Event::EndList);
                Event::StartList {
                    ordered: *ordered,
                    indent: indent.as_deref().map(borrow),
                }
            }
            Block::DefinitionList { indent, items, .. } => {
                self.enter(Step::Definitions(items.iter()), Event::EndDefinitionList);
                Event::StartDefinitionList {
                    indent: indent.as_deref().map(borrow),
                }
            }
            Block::BlockQuote { indent, blocks, .. } => {
                self.enter(Step::Blocks(blocks.iter()), Event::EndBlockQuote);
                Event::StartBlockQuote {
                    indent: indent.as_deref().map(borrow),
                }
            }
            Block::Region {
                format,
                parameter,
                is_for,
                blocks,
                ..
            } => {
                self.enter(Step::Blocks(blocks.iter()), Event::EndRegion);
                Event::StartRegion {
                    format: borrow(format),
                    parameter: borrow(parameter),
                    is_for: *is_for && matches!(blocks.as_slice(), [] | [Block::Paragraph { .. }]),
                }
            }
            Block::CodeBlock { content, .. } => {
                self.enter(Step::Literal(content), Event::EndCodeBlock);
                Event::StartCodeBlock
            }
            Block::RawBlock {
                format,
                parameter,
                content,
                ..
            } => {
                self.enter(Step::Literal(content), Event::EndRawBlock);
                Event::StartRawBlock {
                    format: borrow(format),
                    parameter: borrow(parameter),
                }
            }
            Block::ForBlock {
                format, content, ..
            } => Event::ForBlock {
                format: borrow(format),
                content: borrow(content),
            },
            Block::Encoding { encoding, .. } => Event::Encoding {
                encoding: borrow(encoding),
            },
            Block::Command { name, text, .. } => Event::Command {
                name: borrow(name),
                text: borrow(text),
            },
            Block::NonPod { content, .. } => {
                self.enter(Step::Literal(content), Event::EndNonPod);
                Event::StartNonPod
            }
        }
    }

    fn inline(&mut self, inline: &'a Inline) -> Event<'a> {
        match inline {
            Inline::Text(s, _) => Event::Text(borrow(s)),
            Inline::Entity(name, _) => Event::Entity(borrow(name)),
            Inline::Format {
                code,
                brackets,
                inlines,
                ..
            } => {
                self.enter(
                    Step::Inlines(inlines.iter()),
                    Event::EndFormat { code: *code },
                );
                Event::StartFormat {
                    code: *code,
                    brackets: *brackets,
                }
            }
            Inline::Link {
                text,
                target,
                brackets,
                ..
            } => {
                let children = text.as_deref().unwrap_or_default();
                self.enter(Step::Inlines(children.iter()), Event::EndLink);
                Event::StartLink {
                    target: borrow(target),
                    has_text: text.is_some(),
                    brackets: *brackets,
                }
            }
        }
    }
}
