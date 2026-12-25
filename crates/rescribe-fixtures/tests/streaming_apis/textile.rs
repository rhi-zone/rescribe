//! Streaming-API cross-checks for textile.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};
use textile_fmt::{Block, Inline, TextileDoc, TextileEvent};

type Out<'a> = Vec<TextileEvent<'a>>;

/// The events that `events()` must produce for `doc`.
fn ast_to_events(doc: &TextileDoc) -> Out<'_> {
    let mut out = Vec::new();
    block_events(&doc.blocks, &mut out);
    out
}

fn block_events<'a>(blocks: &'a [Block], out: &mut Out<'a>) {
    use TextileEvent as E;
    for block in blocks {
        match block {
            Block::Paragraph {
                inlines,
                attrs,
                bare,
                ..
            } => {
                out.push(E::StartParagraph {
                    attrs: attrs.clone(),
                    bare: *bare,
                });
                inline_events(inlines, out);
                out.push(E::EndParagraph);
            }
            Block::Heading {
                level,
                inlines,
                attrs,
                ..
            } => {
                out.push(E::StartHeading {
                    level: *level,
                    attrs: attrs.clone(),
                });
                inline_events(inlines, out);
                out.push(E::EndHeading);
            }
            Block::CodeBlock {
                content,
                preformatted,
                attrs,
                ..
            } => out.push(E::CodeBlock {
                content: content.into(),
                preformatted: *preformatted,
                attrs: attrs.clone(),
            }),
            Block::Blockquote {
                blocks,
                attrs,
                cite,
                extended,
                ..
            } => {
                out.push(E::StartBlockquote {
                    attrs: attrs.clone(),
                    cite: cite.clone(),
                    extended: *extended,
                });
                block_events(blocks, out);
                out.push(E::EndBlockquote);
            }
            Block::List { ordered, items, .. } => {
                out.push(E::StartList { ordered: *ordered });
                for item in items {
                    out.push(E::StartListItem {
                        attrs: item.attrs.clone(),
                        number: item.number.clone(),
                    });
                    block_events(&item.blocks, out);
                    out.push(E::EndListItem);
                }
                out.push(E::EndList);
            }
            Block::DefinitionList { style, items, .. } => {
                out.push(E::StartDefinitionList { style: *style });
                for item in items {
                    let attrs = item.attrs.clone();
                    let (start, end) = if item.is_term {
                        (E::StartDefinitionTerm { attrs }, E::EndDefinitionTerm)
                    } else {
                        (E::StartDefinitionDesc { attrs }, E::EndDefinitionDesc)
                    };
                    out.push(start);
                    block_events(&item.blocks, out);
                    out.push(end);
                }
                out.push(E::EndDefinitionList);
            }
            Block::Table {
                attrs,
                summary,
                caption,
                columns,
                rows,
                ..
            } => {
                out.push(E::StartTable {
                    attrs: attrs.clone(),
                    summary: summary.clone(),
                });
                if let Some(caption) = caption {
                    out.push(E::StartTableCaption {
                        attrs: caption.attrs.clone(),
                    });
                    inline_events(&caption.inlines, out);
                    out.push(E::EndTableCaption);
                }
                if let Some(spec) = columns {
                    out.push(E::TableColumns { spec: spec.clone() });
                }
                for row in rows {
                    out.push(E::StartTableRow {
                        attrs: row.attrs.clone(),
                        group: row.group.clone(),
                    });
                    for cell in &row.cells {
                        out.push(E::StartTableCell {
                            is_header: cell.is_header,
                            attrs: cell.attrs.clone(),
                            colspan: cell.colspan,
                            rowspan: cell.rowspan,
                        });
                        block_events(&cell.blocks, out);
                        out.push(E::EndTableCell);
                    }
                    out.push(E::EndTableRow);
                }
                out.push(E::EndTable);
            }
            Block::HorizontalRule { .. } => out.push(E::HorizontalRule),
            Block::FootnoteDef {
                label,
                attrs,
                inlines,
                ..
            } => {
                out.push(E::StartFootnoteDef {
                    label: label.clone(),
                    attrs: attrs.clone(),
                });
                inline_events(inlines, out);
                out.push(E::EndFootnoteDef);
            }
            Block::NoteDef {
                label,
                backlinks,
                attrs,
                inlines,
                ..
            } => {
                out.push(E::StartNoteDef {
                    label: label.clone(),
                    backlinks: *backlinks,
                    attrs: attrs.clone(),
                });
                inline_events(inlines, out);
                out.push(E::EndNoteDef);
            }
            Block::NoteList {
                attrs,
                start,
                backlinks,
                unreferenced,
                ..
            } => out.push(E::NoteList {
                attrs: attrs.clone(),
                start: *start,
                backlinks: *backlinks,
                unreferenced: *unreferenced,
            }),
            Block::LinkAlias { name, url, .. } => out.push(E::LinkAlias {
                name: name.clone(),
                url: url.clone(),
            }),
            Block::Comment { content, .. } => out.push(E::Comment {
                content: content.into(),
            }),
            Block::Raw { content, .. } => out.push(E::RawBlock {
                content: content.into(),
            }),
            Block::Html { content, .. } => out.push(E::HtmlBlock {
                content: content.into(),
            }),
        }
    }
}

fn inline_events<'a>(inlines: &'a [Inline], out: &mut Out<'a>) {
    use TextileEvent as E;
    for inline in inlines {
        let event = match inline {
            Inline::Text(s, _) => E::Text(s.into()),
            Inline::Phrase {
                kind,
                attrs,
                cite,
                bracketed,
                children,
                ..
            } => {
                out.push(E::StartPhrase {
                    kind: *kind,
                    attrs: attrs.clone(),
                    cite: cite.clone(),
                    bracketed: *bracketed,
                });
                inline_events(children, out);
                E::EndPhrase
            }
            Inline::Link {
                url,
                title,
                attrs,
                bracketed,
                children,
                ..
            } => {
                out.push(E::StartLink {
                    url: url.clone(),
                    title: title.clone(),
                    attrs: attrs.clone(),
                    bracketed: *bracketed,
                });
                inline_events(children, out);
                E::EndLink
            }
            Inline::Code(s, _) => E::InlineCode(s.into()),
            Inline::Image {
                url,
                alt,
                attrs,
                href,
                bracketed,
                ..
            } => E::InlineImage {
                url: url.clone(),
                alt: alt.clone(),
                attrs: attrs.clone(),
                href: href.clone(),
                bracketed: *bracketed,
            },
            Inline::FootnoteRef { label, linked, .. } => E::FootnoteRef {
                label: label.clone(),
                linked: *linked,
            },
            Inline::NoteRef {
                label,
                attrs,
                linked,
                ..
            } => E::NoteRef {
                label: label.clone(),
                attrs: attrs.clone(),
                linked: *linked,
            },
            Inline::LineBreak(_) => E::LineBreak,
            Inline::SoftBreak(_) => E::SoftBreak,
            Inline::Raw(s, _) => E::RawInline { content: s.into() },
            Inline::Html(s, _) => E::HtmlInline { content: s.into() },
            Inline::Acronym { text, title, .. } => E::Acronym {
                text: text.clone(),
                title: title.clone(),
            },
        };
        out.push(event);
    }
}

/// Name and input of every fixture.
fn fixtures() -> Vec<(String, Vec<u8>)> {
    let root = fixtures_root().join("textile");
    let fixtures: Vec<_> = std::fs::read_dir(&root)
        .expect("fixtures/textile dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = find_input(&path)?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, std::fs::read(input).expect("read fixture input")))
        })
        .collect();
    assert!(
        fixtures.len() > 10,
        "expected a substantial number of textile fixtures, got {}",
        fixtures.len()
    );
    fixtures
}

#[test]
fn textile_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in fixtures() {
        let (doc, _) = TextileDoc::parse(&input);
        let actual: Vec<_> = TextileDoc::events(&input).collect();
        assert_eq!(
            ast_to_events(&doc),
            actual,
            "events() diverged from the AST for fixture {name}"
        );
    }
}

/// `StreamingParser` gives the events of `events()` however the input is cut,
/// and gives those of a complete block before `finish()`.
#[test]
fn textile_streaming_parser_matches_events_and_is_incremental() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in fixtures() {
        let bulk: Vec<_> = TextileDoc::events(&input).collect();
        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                textile_fmt::StreamingParser::new(|e: TextileEvent<'static>| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}"
                ));
            }
        }
    }

    if result.is_ok() {
        let mut delivered: Vec<TextileEvent<'static>> = Vec::new();
        let mut parser = textile_fmt::StreamingParser::new(|e| delivered.push(e));
        parser.feed(
            b"h1. Title\n\nFirst paragraph.\n\nh2. Sub\n\n\
              Unterminated trailing paragraph with no closing newline",
        );
        drop(parser);
        result = assert_streaming_parser_is_incremental("textile", !delivered.is_empty());
    }

    assert_or_known_failure("textile", "streaming_parser", result);
}

/// `Writer` gives the bytes of `emit()`, and hands on those of a complete
/// paragraph before `finish()`.
#[test]
fn textile_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in fixtures() {
        let (doc, _) = TextileDoc::parse(&input);
        let built = String::from_utf8(doc.emit()).expect("textile emit output is UTF-8");

        let mut w = textile_fmt::writer::Writer::new(Vec::<u8>::new());
        for e in TextileDoc::events(&input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():   \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
    }

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = textile_fmt::writer::Writer::new(ObservableSink(observed.clone()));
        w.write_event(TextileEvent::StartParagraph {
            attrs: Default::default(),
            bare: false,
        });
        w.write_event(TextileEvent::Text("Hello world".into()));
        w.write_event(TextileEvent::EndParagraph);
        let before_finish = observed.borrow().len();
        let _ = w.finish();
        if before_finish == 0 {
            result = Err("Writer wrote nothing to the sink before finish()".to_string());
        }
    }
    assert_or_known_failure("textile", "streaming_writer", result);
}
