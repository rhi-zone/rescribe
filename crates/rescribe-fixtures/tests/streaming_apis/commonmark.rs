//! Streaming-API cross-checks for commonmark-fmt, which the gfm and markdown
//! formats share.
//!
//! There is no incrementality check for `StreamingParser`: pulldown-cmark needs
//! the whole input, so it buffers.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{ObservableSink, assert_or_known_failure};
use rescribe_format_api::{Emit, Parse};

fn commonmark_link_def_events(
    doc: &commonmark_fmt::CmDoc,
) -> Vec<commonmark_fmt::events::Event<'static>> {
    let defs = doc.link_defs.iter();
    defs.map(|def| commonmark_fmt::events::Event::LinkDef {
        label: def.label.clone().into(),
        url: def.url.clone().into(),
        title: def.title.clone().map(Into::into),
    })
    .collect()
}

/// All events but the link definitions, whose place among the blocks only their
/// spans say.
fn commonmark_ast_to_events(
    doc: &commonmark_fmt::CmDoc,
) -> Vec<commonmark_fmt::events::Event<'static>> {
    use commonmark_fmt::events::Event;
    let mut out = vec![Event::StartDocument];
    if let Some(fm) = &doc.frontmatter {
        out.push(Event::FrontMatter {
            kind: fm.kind,
            content: std::borrow::Cow::Owned(fm.content.clone()),
        });
    }
    for b in &doc.blocks {
        commonmark_block_events(b, &mut out);
    }
    out.push(Event::EndDocument);
    out
}

fn commonmark_block_events(
    b: &commonmark_fmt::ast::Block,
    out: &mut Vec<commonmark_fmt::events::Event<'static>>,
) {
    use commonmark_fmt::ast::Block;
    use commonmark_fmt::events::Event;
    use std::borrow::Cow;
    match b {
        Block::Paragraph { inlines, .. } => {
            out.push(Event::StartParagraph);
            for i in inlines {
                commonmark_inline_events(i, out);
            }
            out.push(Event::EndParagraph);
        }
        Block::Heading {
            level,
            style,
            inlines,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                style: *style,
            });
            for i in inlines {
                commonmark_inline_events(i, out);
            }
            out.push(Event::EndHeading { level: *level });
        }
        Block::CodeBlock {
            language,
            content,
            style,
            ..
        } => {
            out.push(Event::CodeBlock {
                language: language.clone().map(Cow::Owned),
                content: Cow::Owned(content.clone()),
                style: *style,
            });
        }
        Block::HtmlBlock { content, .. } => {
            out.push(Event::HtmlBlock(Cow::Owned(content.clone())));
        }
        Block::Blockquote { blocks, .. } => {
            out.push(Event::StartBlockquote);
            for c in blocks {
                commonmark_block_events(c, out);
            }
            out.push(Event::EndBlockquote);
        }
        Block::List {
            kind, items, tight, ..
        } => {
            out.push(Event::StartList {
                kind: *kind,
                tight: *tight,
            });
            for item in items {
                out.push(Event::StartItem {
                    number: item.number,
                    checked: item.checked,
                });
                for c in &item.blocks {
                    commonmark_block_events(c, out);
                }
                out.push(Event::EndItem);
            }
            out.push(Event::EndList);
        }
        Block::ThematicBreak { marker, .. } => {
            out.push(Event::ThematicBreak { marker: *marker });
        }
        Block::Table {
            alignments,
            head,
            rows,
            ..
        } => {
            out.push(Event::StartTable {
                alignments: alignments.clone(),
            });
            out.push(Event::StartTableHead);
            out.push(Event::StartTableRow);
            for cell in &head.cells {
                out.push(Event::StartTableCell);
                for i in &cell.inlines {
                    commonmark_inline_events(i, out);
                }
                out.push(Event::EndTableCell);
            }
            out.push(Event::EndTableRow);
            out.push(Event::EndTableHead);
            for row in rows {
                out.push(Event::StartTableRow);
                for cell in &row.cells {
                    out.push(Event::StartTableCell);
                    for i in &cell.inlines {
                        commonmark_inline_events(i, out);
                    }
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::FootnoteDefinition { label, blocks, .. } => {
            out.push(Event::StartFootnoteDefinition {
                label: Cow::Owned(label.clone()),
            });
            for c in blocks {
                commonmark_block_events(c, out);
            }
            out.push(Event::EndFootnoteDefinition);
        }
        Block::DefinitionList { items, tight, .. } => {
            out.push(Event::StartDefinitionList { tight: *tight });
            for item in items {
                out.push(Event::StartDefinitionListTitle);
                for i in &item.term {
                    commonmark_inline_events(i, out);
                }
                out.push(Event::EndDefinitionListTitle);
                for def_blocks in &item.definitions {
                    out.push(Event::StartDefinitionListDefinition);
                    for c in def_blocks {
                        commonmark_block_events(c, out);
                    }
                    out.push(Event::EndDefinitionListDefinition);
                }
            }
            out.push(Event::EndDefinitionList);
        }
    }
}

fn commonmark_inline_events(
    i: &commonmark_fmt::ast::Inline,
    out: &mut Vec<commonmark_fmt::events::Event<'static>>,
) {
    use commonmark_fmt::ast::Inline;
    use commonmark_fmt::events::Event;
    use std::borrow::Cow;
    match i {
        Inline::Text { content, .. } => out.push(Event::Text(Cow::Owned(content.clone()))),
        Inline::SoftBreak { .. } => out.push(Event::SoftBreak),
        Inline::HardBreak { style, .. } => out.push(Event::HardBreak { style: *style }),
        Inline::Emphasis {
            marker, inlines, ..
        } => {
            out.push(Event::StartEmphasis { marker: *marker });
            for c in inlines {
                commonmark_inline_events(c, out);
            }
            out.push(Event::EndEmphasis);
        }
        Inline::Strong {
            marker, inlines, ..
        } => {
            out.push(Event::StartStrong { marker: *marker });
            for c in inlines {
                commonmark_inline_events(c, out);
            }
            out.push(Event::EndStrong);
        }
        Inline::Strikethrough {
            marker, inlines, ..
        } => {
            out.push(Event::StartStrikethrough { marker: *marker });
            for c in inlines {
                commonmark_inline_events(c, out);
            }
            out.push(Event::EndStrikethrough);
        }
        Inline::Code { content, .. } => out.push(Event::Code(Cow::Owned(content.clone()))),
        Inline::HtmlInline { content, .. } => {
            out.push(Event::HtmlInline(Cow::Owned(content.clone())));
        }
        Inline::Link {
            inlines,
            url,
            title,
            kind,
            ..
        } => {
            out.push(Event::StartLink {
                url: Cow::Owned(url.clone()),
                title: title.clone().map(Cow::Owned),
                kind: kind.clone().map(Cow::Owned),
            });
            for c in inlines {
                commonmark_inline_events(c, out);
            }
            out.push(Event::EndLink);
        }
        Inline::Image {
            inlines,
            url,
            title,
            kind,
            ..
        } => {
            out.push(Event::StartImage {
                url: Cow::Owned(url.clone()),
                title: title.clone().map(Cow::Owned),
                kind: kind.clone().map(Cow::Owned),
            });
            for c in inlines {
                commonmark_inline_events(c, out);
            }
            out.push(Event::EndImage);
        }
        Inline::FootnoteReference { label, .. } => out.push(Event::FootnoteReference {
            label: Cow::Owned(label.clone()),
        }),
        Inline::InlineMath { source, .. } => {
            out.push(Event::InlineMath(Cow::Owned(source.clone())))
        }
        Inline::DisplayMath { source, .. } => {
            out.push(Event::DisplayMath(Cow::Owned(source.clone())));
        }
    }
}

#[test]
fn commonmark_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("commonmark");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/commonmark dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = commonmark_fmt::CmDoc::parse(&input);
        let expected = commonmark_ast_to_events(&doc);
        let Some(actual_iter) = commonmark_fmt::events::events(&input) else {
            continue; // non-UTF8 input: events() returns None, not this check's concern
        };
        let (defs, actual): (Vec<_>, Vec<_>) = actual_iter
            .map(|e| e.into_owned())
            .partition(|e| matches!(e, commonmark_fmt::events::Event::LinkDef { .. }));
        assert_eq!(commonmark_link_def_events(&doc), defs, "{name}");
        checked += 1;
        if expected != actual && result.is_ok() {
            result = Err(format!(
                "events() diverged from the AST projection for fixture {name}:\n  ast-derived: \
                 {expected:?}\n  events():    {actual:?}"
            ));
        }
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of commonmark fixtures, got {checked}"
    );
    assert_or_known_failure("commonmark", "events", result);
}

/// Chunk boundaries don't matter to `StreamingParser`, even inside a character.
#[test]
fn commonmark_streaming_parser_equals_events_over_all_fixtures() {
    let root = fixtures_root().join("commonmark");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/commonmark dir") {
        let path = entry.unwrap().path();
        let Some(input_path) = path.is_dir().then(|| find_input(&path)).flatten() else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let Some(events) = commonmark_fmt::events::events(&input) else {
            continue;
        };
        let expected: Vec<_> = events.map(|e| e.into_owned()).collect();
        for size in [1, 7] {
            let mut actual = Vec::new();
            let mut parser =
                commonmark_fmt::StreamingParser::new(|e: commonmark_fmt::OwnedEvent| {
                    actual.push(e)
                });
            for chunk in input.chunks(size) {
                parser.feed(chunk);
            }
            parser.finish();
            assert_eq!(expected, actual, "{}, chunks of {size}", path.display());
        }
        checked += 1;
    }
    assert!(checked > 10, "only {checked} commonmark fixtures checked");
}

/// The streaming writer matches `emit`, and writes a finished paragraph before
/// `finish()`.
#[test]
fn commonmark_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("commonmark");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/commonmark dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = commonmark_fmt::CmDoc::parse(&input);
        let built = doc.emit();

        let Some(events_iter) = commonmark_fmt::events::events(&input) else {
            continue;
        };
        let mut w = commonmark_fmt::Writer::new(Vec::<u8>::new());
        for e in events_iter {
            w.write_event(e);
        }
        let streamed = w.finish().expect("Writer::finish");

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from build() for fixture {name}"
            ));
        }
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of commonmark fixtures, got {checked}"
    );

    if result.is_ok() {
        use commonmark_fmt::events::Event;
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = commonmark_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartDocument);
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text("Hello world".into()));
        w.write_event(Event::EndParagraph);
        w.write_event(Event::EndDocument);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err("nothing was written before finish()".to_string());
        }
    }
    assert_or_known_failure("commonmark", "streaming_writer", result);
}
