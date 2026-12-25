//! AST writer: walks the tree and feeds the [`Emitter`].
//!
//! Some trees have no representation in Haddock and come out as their nearest
//! equivalent. The messages in [`crate::emitter`] name them all; the `rescribe`
//! module turns those into fidelity warnings.

use std::borrow::Cow;

use crate::ast::{Block, HaddockDoc, Inline, TableRow};
use crate::emitter::Emitter;
use crate::events::Event;

pub use crate::ast::collect_inline_text;

/// Serialize a document.
pub fn build(doc: &HaddockDoc) -> String {
    emit(doc).out
}

/// Serialize a document; also returns what Haddock couldn't express.
#[cfg(feature = "rescribe")]
pub(crate) fn build_with_losses(doc: &HaddockDoc) -> (String, Vec<&'static str>) {
    let emitter = emit(doc);
    (emitter.out, emitter.losses)
}

fn emit(doc: &HaddockDoc) -> Emitter {
    let mut emitter = Emitter::default();
    walk_blocks(&doc.blocks, &mut emitter);
    emitter.finish();
    emitter
}

/// Serialize inline markup, as the text of a paragraph.
pub fn build_inlines(inlines: &[Inline]) -> String {
    let mut emitter = Emitter::default();
    emitter.event(Event::StartParagraph);
    walk_inlines(inlines, &mut emitter);
    emitter.event(Event::EndParagraph);
    let mut out = emitter.out;
    out.truncate(out.trim_end_matches('\n').len());
    out
}

fn walk_blocks(blocks: &[Block], to: &mut Emitter) {
    for block in blocks {
        walk_block(block, to);
    }
}

fn walk_block(block: &Block, to: &mut Emitter) {
    match block {
        Block::Heading { level, inlines, .. } => {
            to.event(Event::StartHeading { level: *level });
            walk_inlines(inlines, to);
            to.event(Event::EndHeading);
        }
        Block::Paragraph { inlines, .. } => {
            to.event(Event::StartParagraph);
            walk_inlines(inlines, to);
            to.event(Event::EndParagraph);
        }
        Block::CodeBlock { content, .. } => to.event(Event::CodeBlock {
            content: Cow::Borrowed(content),
        }),
        Block::AtCodeBlock {
            inlines, fenced, ..
        } => {
            to.event(Event::StartAtCodeBlock { fenced: *fenced });
            walk_inlines(inlines, to);
            to.event(Event::EndAtCodeBlock);
        }
        Block::UnorderedList { items, .. } | Block::OrderedList { items, .. } => {
            let ordered = matches!(block, Block::OrderedList { .. });
            to.event(if ordered {
                Event::StartOrderedList
            } else {
                Event::StartUnorderedList
            });
            for item in items {
                to.event(Event::StartListItem {
                    marker: item.marker.clone(),
                });
                walk_blocks(&item.blocks, to);
                to.event(Event::EndListItem);
            }
            to.event(if ordered {
                Event::EndOrderedList
            } else {
                Event::EndUnorderedList
            });
        }
        Block::DefinitionList { items, .. } => {
            to.event(Event::StartDefinitionList);
            for item in items {
                to.event(Event::StartDefinitionTerm { colon: item.colon });
                walk_inlines(&item.term, to);
                to.event(Event::EndDefinitionTerm);
                to.event(Event::StartDefinitionDesc);
                walk_blocks(&item.blocks, to);
                to.event(Event::EndDefinitionDesc);
            }
            to.event(Event::EndDefinitionList);
        }
        Block::DocTest {
            expression, result, ..
        } => to.event(Event::DocTest {
            expression: Cow::Borrowed(expression),
            result: result.as_deref().map(Cow::Borrowed),
        }),
        Block::Property { content, .. } => to.event(Event::Property {
            content: Cow::Borrowed(content),
        }),
        Block::Since { version, .. } => to.event(Event::Since {
            version: Cow::Borrowed(version),
        }),
        Block::Table { header, body, .. } => {
            to.event(Event::StartTable);
            walk_rows(header, true, to);
            walk_rows(body, false, to);
            to.event(Event::EndTable);
        }
    }
}

fn walk_rows(rows: &[TableRow], header: bool, to: &mut Emitter) {
    for row in rows {
        to.event(Event::StartTableRow { header });
        for cell in &row.cells {
            to.event(Event::StartTableCell {
                colspan: cell.colspan,
                rowspan: cell.rowspan,
            });
            walk_inlines(&cell.inlines, to);
            to.event(Event::EndTableCell);
        }
        to.event(Event::EndTableRow);
    }
}

fn walk_inlines(inlines: &[Inline], to: &mut Emitter) {
    for inline in inlines {
        walk_inline(inline, to);
    }
}

fn walk_inline(inline: &Inline, to: &mut Emitter) {
    match inline {
        Inline::Text(s, _) => to.event(Event::Text(Cow::Borrowed(s))),
        Inline::Code(children, _) => {
            to.event(Event::StartCode);
            walk_inlines(children, to);
            to.event(Event::EndCode);
        }
        Inline::Strong(children, _) => {
            to.event(Event::StartStrong);
            walk_inlines(children, to);
            to.event(Event::EndStrong);
        }
        Inline::Emphasis(children, _) => {
            to.event(Event::StartEmphasis);
            walk_inlines(children, to);
            to.event(Event::EndEmphasis);
        }
        Inline::Identifier {
            namespace,
            open,
            name,
            close,
            ..
        } => to.event(Event::Identifier {
            namespace: *namespace,
            open: *open,
            name: Cow::Borrowed(name),
            close: *close,
        }),
        Inline::ModuleLink { module, label, .. } => {
            to.event(Event::StartModuleLink {
                module: Cow::Borrowed(module),
                labeled: label.is_some(),
            });
            walk_inlines(label.as_deref().unwrap_or_default(), to);
            to.event(Event::EndModuleLink);
        }
        Inline::Link {
            url, label, syntax, ..
        } => {
            to.event(Event::StartLink {
                url: Cow::Borrowed(url),
                syntax: *syntax,
            });
            walk_inlines(label, to);
            to.event(Event::EndLink);
        }
        Inline::Image {
            url, alt, syntax, ..
        } => {
            to.event(Event::StartImage {
                url: Cow::Borrowed(url),
                syntax: *syntax,
            });
            walk_inlines(alt, to);
            to.event(Event::EndImage);
        }
        Inline::Anchor(name, _) => to.event(Event::Anchor(Cow::Borrowed(name))),
        Inline::MathInline(tex, _) => to.event(Event::MathInline(Cow::Borrowed(tex))),
        Inline::MathDisplay(tex, _) => to.event(Event::MathDisplay(Cow::Borrowed(tex))),
    }
}
