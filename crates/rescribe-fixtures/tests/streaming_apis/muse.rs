//! Streaming-API cross-checks for muse.

use std::borrow::Cow;

use muse_fmt::{
    Block, Emit as _, Events as _, Inline, MuseDoc, MuseEvent, OwnedMuseEvent, Parse as _,
    StreamingParser, Writer,
};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

use crate::common::{find_input, fixtures_root};

/// Name and content of every muse fixture's input.
fn inputs() -> Vec<(String, Vec<u8>)> {
    let root = fixtures_root().join("muse");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/muse dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 20, "found only {} fixtures", inputs.len());
    inputs
}

fn owned_events(input: &[u8]) -> Vec<OwnedMuseEvent> {
    MuseDoc::events(input).map(MuseEvent::into_owned).collect()
}

fn owned(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_owned())
}

fn blocks(out: &mut Vec<OwnedMuseEvent>, list: &[Block]) {
    for b in list {
        block(out, b);
    }
}

fn wrap(
    out: &mut Vec<OwnedMuseEvent>,
    start: OwnedMuseEvent,
    children: &[Block],
    end: OwnedMuseEvent,
) {
    out.push(start);
    blocks(out, children);
    out.push(end);
}

fn span(
    out: &mut Vec<OwnedMuseEvent>,
    start: OwnedMuseEvent,
    children: &[Inline],
    end: OwnedMuseEvent,
) {
    out.push(start);
    inlines(out, children);
    out.push(end);
}

fn block(out: &mut Vec<OwnedMuseEvent>, b: &Block) {
    match b {
        Block::Paragraph { inlines, .. } => span(
            out,
            MuseEvent::StartParagraph,
            inlines,
            MuseEvent::EndParagraph,
        ),
        Block::Heading {
            level,
            anchor,
            inlines,
            ..
        } => span(
            out,
            MuseEvent::StartHeading {
                level: *level,
                anchor: anchor.clone(),
            },
            inlines,
            MuseEvent::EndHeading,
        ),
        Block::CodeBlock {
            content, syntax, ..
        } => out.push(MuseEvent::CodeBlock {
            content: owned(content),
            syntax: *syntax,
        }),
        Block::Blockquote {
            children, syntax, ..
        } => wrap(
            out,
            MuseEvent::StartBlockquote { syntax: *syntax },
            children,
            MuseEvent::EndBlockquote,
        ),
        Block::CenteredBlock {
            children, syntax, ..
        } => wrap(
            out,
            MuseEvent::StartCenteredBlock { syntax: *syntax },
            children,
            MuseEvent::EndCenteredBlock,
        ),
        Block::RightBlock {
            children, syntax, ..
        } => wrap(
            out,
            MuseEvent::StartRightBlock { syntax: *syntax },
            children,
            MuseEvent::EndRightBlock,
        ),
        Block::Region { kind, children, .. } => wrap(
            out,
            MuseEvent::StartRegion { kind: kind.clone() },
            children,
            MuseEvent::EndRegion,
        ),
        Block::List {
            kind,
            indent,
            items,
            ..
        } => {
            out.push(MuseEvent::StartList {
                kind: *kind,
                indent: *indent,
            });
            for item in items {
                wrap(
                    out,
                    MuseEvent::StartListItem,
                    &item.children,
                    MuseEvent::EndListItem,
                );
            }
            out.push(MuseEvent::EndList);
        }
        Block::DefinitionList { indent, items, .. } => {
            out.push(MuseEvent::StartDefinitionList { indent: *indent });
            for item in items {
                span(
                    out,
                    MuseEvent::StartDefinitionTerm,
                    &item.term,
                    MuseEvent::EndDefinitionTerm,
                );
                for description in &item.descriptions {
                    wrap(
                        out,
                        MuseEvent::StartDefinitionDesc,
                        description,
                        MuseEvent::EndDefinitionDesc,
                    );
                }
            }
            out.push(MuseEvent::EndDefinitionList);
        }
        Block::HorizontalRule { .. } => out.push(MuseEvent::HorizontalRule),
        Block::PageBreak { .. } => out.push(MuseEvent::PageBreak),
        Block::Verse { lines, syntax, .. } => {
            out.push(MuseEvent::StartVerse { syntax: *syntax });
            for line in lines {
                span(
                    out,
                    MuseEvent::StartVerseLine {
                        indent: line.indent,
                    },
                    &line.inlines,
                    MuseEvent::EndVerseLine,
                );
            }
            out.push(MuseEvent::EndVerse);
        }
        Block::LiteralBlock {
            style,
            exact,
            content,
            ..
        } => out.push(MuseEvent::LiteralBlock {
            style: style.as_deref().map(owned),
            exact: *exact,
            content: owned(content),
        }),
        Block::SrcBlock { lang, content, .. } => out.push(MuseEvent::SrcBlock {
            lang: lang.as_deref().map(owned),
            content: owned(content),
        }),
        Block::Comment {
            content, syntax, ..
        } => out.push(MuseEvent::Comment {
            content: owned(content),
            syntax: *syntax,
        }),
        Block::Evaluated { source, .. } => out.push(MuseEvent::EvaluatedBlock {
            source: owned(source),
        }),
        Block::GridTable { content, .. } => out.push(MuseEvent::GridTable {
            content: owned(content),
        }),
        Block::Table { rows, .. } => {
            out.push(MuseEvent::StartTable);
            for row in rows {
                out.push(MuseEvent::StartTableRow {
                    kind: row.kind.clone(),
                });
                for cell in &row.cells {
                    span(
                        out,
                        MuseEvent::StartTableCell,
                        &cell.inlines,
                        MuseEvent::EndTableCell,
                    );
                }
                out.push(MuseEvent::EndTableRow);
            }
            out.push(MuseEvent::EndTable);
        }
        Block::FootnoteDef {
            label,
            secondary,
            children,
            ..
        } => wrap(
            out,
            MuseEvent::StartFootnoteDef {
                label: owned(label),
                secondary: *secondary,
            },
            children,
            MuseEvent::EndFootnoteDef,
        ),
    }
}

fn inlines(out: &mut Vec<OwnedMuseEvent>, list: &[Inline]) {
    for i in list {
        inline(out, i);
    }
}

fn inline(out: &mut Vec<OwnedMuseEvent>, i: &Inline) {
    match i {
        Inline::Text(s, _) => out.push(MuseEvent::Text(owned(s))),
        Inline::SoftBreak(_) => out.push(MuseEvent::SoftBreak),
        Inline::NonBreakingSpace(_) => out.push(MuseEvent::NonBreakingSpace),
        Inline::LineBreak(_) => out.push(MuseEvent::LineBreak),
        Inline::Bold(children, syntax, _) => span(
            out,
            MuseEvent::StartBold { syntax: *syntax },
            children,
            MuseEvent::EndBold,
        ),
        Inline::Italic(children, syntax, _) => span(
            out,
            MuseEvent::StartItalic { syntax: *syntax },
            children,
            MuseEvent::EndItalic,
        ),
        Inline::Underline(children, _) => span(
            out,
            MuseEvent::StartUnderline,
            children,
            MuseEvent::EndUnderline,
        ),
        Inline::Strikethrough(children, _) => span(
            out,
            MuseEvent::StartStrikethrough,
            children,
            MuseEvent::EndStrikethrough,
        ),
        Inline::Superscript(children, _) => span(
            out,
            MuseEvent::StartSuperscript,
            children,
            MuseEvent::EndSuperscript,
        ),
        Inline::Subscript(children, _) => span(
            out,
            MuseEvent::StartSubscript,
            children,
            MuseEvent::EndSubscript,
        ),
        Inline::Span { kind, children, .. } => span(
            out,
            MuseEvent::StartSpan { kind: kind.clone() },
            children,
            MuseEvent::EndSpan,
        ),
        Inline::Link { url, children, .. } => span(
            out,
            MuseEvent::StartLink { url: owned(url) },
            children,
            MuseEvent::EndLink,
        ),
        Inline::Image {
            src,
            options,
            children,
            ..
        } => span(
            out,
            MuseEvent::StartImage {
                src: owned(src),
                options: options.as_deref().map(owned),
            },
            children,
            MuseEvent::EndImage,
        ),
        Inline::Code(s, syntax, _) => out.push(MuseEvent::Code {
            content: owned(s),
            syntax: *syntax,
        }),
        Inline::FootnoteRef {
            label, secondary, ..
        } => out.push(MuseEvent::FootnoteRef {
            label: owned(label),
            secondary: *secondary,
        }),
        Inline::Anchor { name, .. } => out.push(MuseEvent::Anchor { name: owned(name) }),
        Inline::Ruby { base, text, .. } => out.push(MuseEvent::Ruby {
            base: owned(base),
            text: owned(text),
        }),
        Inline::Math(s, _) => out.push(MuseEvent::Math(owned(s))),
        Inline::Literal {
            style,
            exact,
            content,
            ..
        } => out.push(MuseEvent::Literal {
            style: style.as_deref().map(owned),
            exact: *exact,
            content: owned(content),
        }),
        Inline::Evaluated { source, .. } => out.push(MuseEvent::Evaluated {
            source: owned(source),
        }),
        Inline::Cite { kind, content, .. } => out.push(MuseEvent::Cite {
            kind: kind.as_deref().map(owned),
            content: owned(content),
        }),
    }
}

/// The events that `events()` has to give for a document.
fn document(doc: &MuseDoc) -> Vec<OwnedMuseEvent> {
    let mut out = vec![MuseEvent::StartDocument];
    for d in &doc.directives {
        out.push(MuseEvent::Directive {
            name: owned(&d.name),
            value: owned(&d.value),
        });
    }
    blocks(&mut out, &doc.blocks);
    out.push(MuseEvent::EndDocument);
    out
}

#[test]
fn muse_events_match_the_ast() {
    for (name, input) in inputs() {
        let (doc, _) = MuseDoc::parse(&input);
        assert_eq!(owned_events(&input), document(&doc), "fixture {name}");
    }
}

#[test]
fn muse_streaming_parser_matches_events_and_is_incremental() {
    let mut result = Ok(());
    for (name, input) in inputs() {
        let expected = owned_events(&input);
        for (chunking, chunks) in adversarial_chunkings(&input) {
            let mut got = Vec::new();
            let mut parser = StreamingParser::new(|e| got.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if got != expected && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name}, chunking {chunking}"
                ));
            }
        }
    }
    if result.is_ok() {
        let mut got = Vec::new();
        let mut parser = StreamingParser::new(|e: OwnedMuseEvent| got.push(e));
        parser.feed(b"* Heading\n\nAn unfinished paragraph");
        drop(parser);
        if !got.contains(&MuseEvent::EndHeading) {
            result = Err("a finished heading isn't delivered before finish()".to_owned());
        }
    }
    assert_or_known_failure("muse", "streaming_parser", result);
}

#[test]
fn muse_streaming_writer_matches_emit_and_is_incremental() {
    let mut result = Ok(());
    for (name, input) in inputs() {
        let built = MuseDoc::parse(&input).0.emit();
        let mut w = Writer::new(Vec::new());
        for event in MuseDoc::events(&input) {
            w.write_event(event);
        }
        let streamed = w.finish();
        if streamed != built && result.is_ok() {
            result = Err(format!(
                "Writer diverged from emit() for fixture {name}:\n  emit():   {:?}\n  streamed: {:?}",
                String::from_utf8_lossy(&built),
                String::from_utf8_lossy(&streamed),
            ));
        }
    }
    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = Writer::new(ObservableSink(observed.clone()));
        for event in MuseDoc::events(b"* Hello\n\nWorld\n") {
            w.write_event(event);
            if observed.borrow().starts_with(b"* Hello\n") {
                break;
            }
        }
        if observed.borrow().is_empty() {
            result = Err("a finished heading isn't written before finish()".to_owned());
        }
    }
    assert_or_known_failure("muse", "streaming_writer", result);
}
