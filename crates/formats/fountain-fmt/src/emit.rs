//! Fountain emitter: AST → text.

use std::borrow::Cow;

use crate::ast::{Block, BlockKind, FountainDoc, Inline};
use crate::events::{DialogueGroup, DialogueRole, Event};
use crate::writer::Writer;

/// Build a Fountain string from a [`FountainDoc`].
pub fn emit(doc: &FountainDoc) -> String {
    let mut writer = Writer::new(Vec::new());
    visit_events(doc, |event| writer.write_event(event));
    // The writer only ever writes whole `str`s.
    String::from_utf8(writer.finish()).unwrap_or_default()
}

/// Call `visit` with the events of `doc`: the same sequence
/// [`events`](crate::events()) yields for the source it was parsed from.
pub fn visit_events<'a>(doc: &'a FountainDoc, mut visit: impl FnMut(Event<'a>)) {
    let visit = &mut visit;
    let mut group = DialogueGroup::default();
    visit(Event::StartDocument);
    if doc.leading_blank_lines > 0 && !doc.title_page.is_empty() {
        visit(Event::BlankLines {
            count: doc.leading_blank_lines,
        });
    }
    for field in &doc.title_page {
        visit(Event::Metadata {
            key: Cow::Borrowed(&field.key),
            value: Cow::Borrowed(&field.value),
        });
    }
    for block in &doc.blocks {
        visit_block(block, &mut group, visit);
    }
    group.end_document(doc.trailing_blank_lines, visit);
}

pub(crate) fn dialogue_role(kind: &BlockKind) -> DialogueRole {
    match kind {
        BlockKind::Character { .. } => DialogueRole::Cue,
        BlockKind::Dialogue { .. } | BlockKind::Parenthetical { .. } => DialogueRole::Speech,
        BlockKind::Lyric { .. }
        | BlockKind::Boneyard {
            same_line: true, ..
        } => DialogueRole::Either,
        _ => DialogueRole::Outside,
    }
}

fn visit_block<'a>(block: &'a Block, group: &mut DialogueGroup, visit: &mut impl FnMut(Event<'a>)) {
    let role = dialogue_role(&block.kind);
    group.before_block(role, block.blank_lines, visit);

    let (start, content, end) = match &block.kind {
        BlockKind::Note { text } => {
            visit(Event::NoteBlock(Cow::Borrowed(text)));
            return;
        }
        BlockKind::PageBreak { equals } => {
            visit(Event::PageBreak { equals: *equals });
            return;
        }
        BlockKind::Boneyard { text, same_line } => {
            visit(Event::BoneyardBlock {
                text: Cow::Borrowed(text),
                same_line: *same_line,
            });
            return;
        }
        BlockKind::SceneHeading {
            content,
            number,
            forced,
            ..
        } => (
            Event::StartSceneHeading { forced: *forced },
            content,
            Event::EndSceneHeading {
                number: number.as_deref().map(Cow::Borrowed),
            },
        ),
        BlockKind::Action { content, forced } => (
            Event::StartAction { forced: *forced },
            content,
            Event::EndAction,
        ),
        BlockKind::Character {
            content,
            forced,
            dual,
            ..
        } => (
            Event::StartCharacter {
                forced: *forced,
                dual: *dual,
            },
            content,
            Event::EndCharacter,
        ),
        BlockKind::Dialogue { content } => (Event::StartDialogue, content, Event::EndDialogue),
        BlockKind::Parenthetical { content } => {
            (Event::StartParenthetical, content, Event::EndParenthetical)
        }
        BlockKind::Transition { content, forced } => (
            Event::StartTransition { forced: *forced },
            content,
            Event::EndTransition,
        ),
        BlockKind::Centered { content, .. } => (Event::StartCentered, content, Event::EndCentered),
        BlockKind::Lyric { content } => (Event::StartLyric, content, Event::EndLyric),
        BlockKind::Synopsis { content } => (Event::StartSynopsis, content, Event::EndSynopsis),
        BlockKind::Section { level, content } => (
            Event::StartSection { level: *level },
            content,
            Event::EndSection,
        ),
    };
    visit(start);
    visit_inlines(content, visit);
    if let BlockKind::SceneHeading { trailing, .. }
    | BlockKind::Character { trailing, .. }
    | BlockKind::Centered { trailing, .. } = &block.kind
        && !trailing.is_empty()
    {
        visit(Event::Trailing);
        visit_inlines(trailing, visit);
    }
    visit(end);
}

fn visit_inlines<'a>(content: &'a [Inline], visit: &mut impl FnMut(Event<'a>)) {
    for inline in content {
        match inline {
            Inline::Text { text, .. } => visit(Event::Text(Cow::Borrowed(text))),
            Inline::Bold { content, .. } => {
                visit(Event::StartBold);
                visit_inlines(content, visit);
                visit(Event::EndBold);
            }
            Inline::Italic { content, .. } => {
                visit(Event::StartItalic);
                visit_inlines(content, visit);
                visit(Event::EndItalic);
            }
            Inline::Underline { content, .. } => {
                visit(Event::StartUnderline);
                visit_inlines(content, visit);
                visit(Event::EndUnderline);
            }
            Inline::Note { text, .. } => visit(Event::Note(Cow::Borrowed(text))),
            Inline::Boneyard { text, .. } => visit(Event::Boneyard(Cow::Borrowed(text))),
            Inline::LineBreak { .. } => visit(Event::LineBreak),
        }
    }
}
