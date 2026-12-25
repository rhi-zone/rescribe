//! Streaming-API cross-checks for pod.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use pod_fmt::{Block, Event, Inline, OwnedEvent, PodDoc, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

/// The events of a tree. Adjacent [`Event::Literal`]s have to be joined before
/// comparing with these, since a tree doesn't tell where its content was split.
fn block_events(blocks: &[Block], out: &mut Vec<OwnedEvent>) {
    fn literal(content: &str, out: &mut Vec<OwnedEvent>) {
        if !content.is_empty() {
            out.push(Event::Literal(content.to_string().into()));
        }
    }
    let own = |s: &Option<String>| s.clone().map(Into::into);
    for block in blocks {
        match block {
            Block::Heading { level, inlines, .. } => {
                out.push(Event::StartHeading { level: *level });
                inline_events(inlines, out);
                out.push(Event::EndHeading);
            }
            Block::Paragraph { inlines, .. } => {
                out.push(Event::StartParagraph);
                inline_events(inlines, out);
                out.push(Event::EndParagraph);
            }
            Block::CodeBlock { content, .. } => {
                out.push(Event::StartCodeBlock);
                literal(content, out);
                out.push(Event::EndCodeBlock);
            }
            Block::List {
                ordered,
                indent,
                items,
                ..
            } => {
                out.push(Event::StartList {
                    ordered: *ordered,
                    indent: own(indent),
                });
                for item in items {
                    out.push(Event::StartListItem {
                        marker: item.marker.clone().into(),
                        inline: item.inline,
                    });
                    block_events(&item.blocks, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::DefinitionList { indent, items, .. } => {
                out.push(Event::StartDefinitionList {
                    indent: own(indent),
                });
                for item in items {
                    out.push(Event::StartDefinitionTerm);
                    inline_events(&item.term, out);
                    out.push(Event::EndDefinitionTerm);
                    out.push(Event::StartDefinitionDesc);
                    block_events(&item.desc, out);
                    out.push(Event::EndDefinitionDesc);
                }
                out.push(Event::EndDefinitionList);
            }
            Block::BlockQuote { indent, blocks, .. } => {
                out.push(Event::StartBlockQuote {
                    indent: own(indent),
                });
                block_events(blocks, out);
                out.push(Event::EndBlockQuote);
            }
            Block::RawBlock {
                format,
                parameter,
                content,
                ..
            } => {
                out.push(Event::StartRawBlock {
                    format: format.clone().into(),
                    parameter: parameter.clone().into(),
                });
                literal(content, out);
                out.push(Event::EndRawBlock);
            }
            Block::ForBlock {
                format, content, ..
            } => out.push(Event::ForBlock {
                format: format.clone().into(),
                content: content.clone().into(),
            }),
            Block::Region {
                format,
                parameter,
                is_for,
                blocks,
                ..
            } => {
                out.push(Event::StartRegion {
                    format: format.clone().into(),
                    parameter: parameter.clone().into(),
                    is_for: *is_for,
                });
                block_events(blocks, out);
                out.push(Event::EndRegion);
            }
            Block::Encoding { encoding, .. } => out.push(Event::Encoding {
                encoding: encoding.clone().into(),
            }),
            Block::Command { name, text, .. } => out.push(Event::Command {
                name: name.clone().into(),
                text: text.clone().into(),
            }),
            Block::NonPod { content, .. } => {
                out.push(Event::StartNonPod);
                literal(content, out);
                out.push(Event::EndNonPod);
            }
        }
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        match inline {
            Inline::Text(s, _) => out.push(Event::Text(s.clone().into())),
            Inline::Entity(name, _) => out.push(Event::Entity(name.clone().into())),
            Inline::Format {
                code,
                brackets,
                inlines,
                ..
            } => {
                out.push(Event::StartFormat {
                    code: *code,
                    brackets: *brackets,
                });
                inline_events(inlines, out);
                out.push(Event::EndFormat { code: *code });
            }
            Inline::Link {
                text,
                target,
                brackets,
                ..
            } => {
                out.push(Event::StartLink {
                    target: target.clone().into(),
                    has_text: text.is_some(),
                    brackets: *brackets,
                });
                inline_events(text.as_deref().unwrap_or_default(), out);
                out.push(Event::EndLink);
            }
        }
    }
}

fn join_literals(events: Vec<OwnedEvent>) -> Vec<OwnedEvent> {
    let mut out: Vec<OwnedEvent> = Vec::new();
    for event in events {
        match (out.last_mut(), event) {
            (Some(Event::Literal(s)), Event::Literal(piece)) => s.to_mut().push_str(&piece),
            (_, event) => out.push(event),
        }
    }
    out
}

fn events(input: &[u8]) -> Vec<OwnedEvent> {
    PodDoc::events(input).map(Event::into_owned).collect()
}

/// The name and content of every fixture's input.
fn inputs() -> Vec<(String, Vec<u8>)> {
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(fixtures_root().join("pod")).expect("fixtures/pod dir") {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        if let Some(path) = find_input(&dir) {
            let name = dir.file_name().unwrap().to_string_lossy().to_string();
            inputs.push((name, std::fs::read(path).expect("read fixture input")));
        }
    }
    assert!(inputs.len() > 10, "found only {} fixtures", inputs.len());
    inputs
}

#[test]
fn pod_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in inputs() {
        let (doc, _) = PodDoc::parse(&input);
        let mut expected = Vec::new();
        block_events(&doc.blocks, &mut expected);
        assert_eq!(expected, join_literals(events(&input)), "fixture {name}");
    }
}

#[test]
fn pod_streaming_parser_matches_events_and_is_incremental() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let expected = events(&input);
        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if expected != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}"
                ));
            }
        }
    }

    // A complete heading and paragraph, then one that isn't.
    if result.is_ok() {
        let mut delivered: Vec<OwnedEvent> = Vec::new();
        let mut parser = StreamingParser::new(|e| delivered.push(e));
        parser.feed(b"=head1 Title\n\nComplete paragraph.\n\nUnfinished paragraph");
        drop(parser);
        result = assert_streaming_parser_is_incremental("pod", !delivered.is_empty());
    }
    assert_or_known_failure("pod", "streaming_parser", result);
}

#[test]
fn pod_streaming_writer_matches_builder_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let built = PodDoc::parse(&input).0.emit();
        let mut writer = Writer::new(Vec::<u8>::new());
        for event in PodDoc::events(&input) {
            writer.write_event(event);
        }
        let streamed = writer.finish();
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():   {:?}\n  \
                 streamed: {:?}",
                String::from_utf8_lossy(&built),
                String::from_utf8_lossy(&streamed),
            ));
        }
    }

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut writer = Writer::new(ObservableSink(observed.clone()));
        writer.write_event(Event::StartParagraph);
        writer.write_event(Event::Text("Hello world".into()));
        writer.write_event(Event::EndParagraph);
        if observed.borrow().is_empty() {
            result = Err("Writer wrote nothing for a complete paragraph before finish()".into());
        }
    }
    assert_or_known_failure("pod", "streaming_writer", result);
}
