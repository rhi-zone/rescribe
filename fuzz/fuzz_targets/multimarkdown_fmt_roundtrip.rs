#![no_main]

//! Round trip of the AST: `parse(emit(ast)) == ast` for generated documents,
//! and the streaming writer writes what `emit` does.
//!
//! The generator only makes documents that MultiMarkdown can express:
//!
//! - Text is lowercase words, or words around characters that need escaping.
//! - Adjacent text is merged, as parsing does, and other inlines are separated by
//!   a space, since `[a]` before `[#b]` would be one citation.
//! - A cross-reference at the end of a heading is collapsed, as it would be the
//!   heading's label otherwise.

use libfuzzer_sys::fuzz_target;
use multimarkdown_fmt::{
    EmphasisMarker, HeadingStyle, MathStyle, MetadataEntry, MetadataStyle, MmdBlock, MmdDoc,
    MmdInline, NoteKind, ScriptStyle, Span, ThematicBreakMarker,
};
use rescribe_format_api::{Emit as _, Events as _, Parse as _, StreamingWrite as _};

/// Append text, merging it with text at the end.
fn push_text(v: &mut Vec<MmdInline>, s: &str) {
    if let Some(MmdInline::Text { content, .. }) = v.last_mut() {
        content.push_str(s);
    } else {
        v.push(MmdInline::Text {
            content: s.to_string(),
            span: Span::NONE,
        });
    }
}

struct Gen<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Gen<'a> {
    fn new(data: &'a [u8]) -> Self {
        Gen { data, pos: 0 }
    }

    fn byte(&mut self) -> u8 {
        if self.pos < self.data.len() {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        } else {
            0
        }
    }

    fn maybe(&mut self) -> bool {
        self.byte() % 2 == 0
    }

    /// Lowercase letters, never empty.
    fn word(&mut self, n: usize) -> String {
        let s: String = (0..n)
            .map(|_| ((self.byte() % 26) + b'a') as char)
            .collect();
        if s.is_empty() { "x".to_string() } else { s }
    }

    /// Words separated by single spaces.
    fn phrase(&mut self, words: usize) -> String {
        (0..words.max(1))
            .map(|_| self.word(4))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn text(&mut self) -> MmdInline {
        const SPECIAL: [&str; 12] = [
            "", "", "[", "]", "^", "~", "\\", "#", "[#", "]:", "\\(", "\\[",
        ];
        let special = SPECIAL[usize::from(self.byte()) % SPECIAL.len()];
        MmdInline::Text {
            content: format!("{}{special}{}", self.word(3), self.word(3)),
            span: Span::NONE,
        }
    }

    fn marker(&mut self) -> EmphasisMarker {
        if self.maybe() {
            EmphasisMarker::Asterisk
        } else {
            EmphasisMarker::Underscore
        }
    }

    fn kind(&mut self) -> NoteKind {
        match self.byte() % 3 {
            0 => NoteKind::Citation,
            1 => NoteKind::Glossary,
            _ => NoteKind::Abbreviation,
        }
    }

    fn inline(&mut self, depth: u8) -> MmdInline {
        let span = Span::NONE;
        if depth >= 2 {
            return self.text();
        }
        match self.byte() % 10 {
            0 => MmdInline::Emphasis {
                marker: self.marker(),
                inlines: vec![self.text()],
                span,
            },
            1 => MmdInline::Strong {
                marker: self.marker(),
                inlines: vec![self.text()],
                span,
            },
            2 => MmdInline::Citation {
                locator: if self.maybe() {
                    self.inlines(2)
                } else {
                    Vec::new()
                },
                label: self.word(6),
                span,
            },
            3 => MmdInline::CrossReference {
                inlines: self.inlines(2),
                collapsed: self.maybe(),
                span,
            },
            4 => MmdInline::Note {
                kind: self.kind(),
                inlines: self.inlines(2),
                span,
            },
            5 => MmdInline::Superscript {
                style: ScriptStyle::Delimited,
                inlines: vec![self.text()],
                span,
            },
            6 => MmdInline::Subscript {
                style: ScriptStyle::Delimited,
                inlines: vec![self.text()],
                span,
            },
            7 => MmdInline::DisplayMath {
                source: self.word(5),
                style: MathStyle::Backslashes,
                span,
            },
            _ => self.text(),
        }
    }

    fn inlines(&mut self, depth: u8) -> Vec<MmdInline> {
        let count = (self.byte() % 3) + 1;
        let mut v: Vec<MmdInline> = Vec::new();
        for i in 0..count {
            if i > 0 {
                push_text(&mut v, " ");
            }
            match self.inline(depth) {
                MmdInline::Text { content, .. } => push_text(&mut v, &content),
                inline => v.push(inline),
            }
        }
        v
    }

    fn block(&mut self) -> MmdBlock {
        match self.byte() % 4 {
            0 => {
                let mut inlines = self.inlines(0);
                if let Some(MmdInline::CrossReference {
                    collapsed: collapsed @ false,
                    ..
                }) = inlines.last_mut()
                {
                    *collapsed = true;
                }
                MmdBlock::Heading {
                    level: (self.byte() % 6) + 1,
                    style: HeadingStyle::Atx,
                    inlines,
                    anchor: self.maybe().then(|| self.word(6)),
                    span: Span::NONE,
                }
            }
            1 => MmdBlock::NoteDefinition {
                kind: self.kind(),
                label: self.word(6),
                content: self.inlines(0),
                span: Span::NONE,
            },
            2 => MmdBlock::ThematicBreak {
                marker: ThematicBreakMarker::Asterisk,
                span: Span::NONE,
            },
            _ => MmdBlock::Paragraph {
                inlines: self.inlines(0),
                span: Span::NONE,
            },
        }
    }

    fn metadata(&mut self) -> (Vec<MetadataEntry>, MetadataStyle) {
        let count = self.byte() % 3;
        if count == 0 {
            return (Vec::new(), MetadataStyle::None);
        }
        let entries = (0..count)
            .map(|_| MetadataEntry {
                key: self.word(6),
                value: self.phrase(2),
                span: Span::NONE,
            })
            .collect();
        let style = if self.maybe() {
            MetadataStyle::Bare
        } else {
            MetadataStyle::Delimited
        };
        (entries, style)
    }

    fn doc(&mut self) -> MmdDoc {
        let (metadata, metadata_style) = self.metadata();
        let count = (self.byte() % 4) + 1;
        let blocks = (0..count).map(|_| self.block()).collect();
        MmdDoc {
            metadata,
            metadata_style,
            front_matter: None,
            blocks,
            link_defs: Vec::new(),
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }

    let mut g = Gen::new(data);
    let doc = g.doc();

    let emitted = doc.emit();
    let emitted_str = match std::str::from_utf8(&emitted) {
        Ok(s) => s,
        Err(_) => return,
    };

    let mut writer = MmdDoc::writer(Vec::new());
    for event in MmdDoc::events(&emitted) {
        writer.write_event(event);
    }
    assert_eq!(
        writer.finish().unwrap(),
        emitted,
        "the writer and emit differ\n  emitted: {emitted_str}"
    );

    let (doc2, diags) = MmdDoc::parse(emitted.as_slice());
    assert!(
        diags.is_empty(),
        "unexpected diagnostics reparsing generated document: {diags:?}\nemitted: {emitted_str}"
    );

    assert_eq!(
        doc.strip_spans(),
        doc2.strip_spans(),
        "multimarkdown-fmt roundtrip mismatch\n  emitted: {emitted_str}"
    );
});
