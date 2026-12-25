//! Streaming-API cross-checks for ansi.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use ansi_fmt::{AnsiDoc, Event, OwnedEvent, StreamingParser, Style, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

fn inputs() -> Vec<(String, Vec<u8>)> {
    let root = fixtures_root().join("ansi");
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(&root).expect("fixtures/ansi dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        if let Some(input) = find_input(&path) {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            inputs.push((name, std::fs::read(&input).expect("read fixture input")));
        }
    }
    assert!(
        inputs.len() > 10,
        "expected a substantial number of ansi fixtures, got {}",
        inputs.len()
    );
    inputs
}

fn owned_events(input: &[u8]) -> Vec<OwnedEvent> {
    AnsiDoc::events(input).map(|e| e.into_owned()).collect()
}

#[test]
fn ansi_events_match_ast() {
    for (name, input) in inputs() {
        let (doc, _) = AnsiDoc::parse(&input);
        let from_ast: Vec<Event<'_>> = doc.nodes.iter().map(|n| n.as_event()).collect();
        assert_eq!(owned_events(&input), from_ast, "fixture {name}");
    }
}

#[test]
fn ansi_streaming_parser_matches_events_under_adversarial_chunking() {
    let check = || {
        for (name, input) in inputs() {
            let bulk = owned_events(&input);
            for (chunking, chunks) in adversarial_chunkings(&input) {
                let mut streamed = Vec::new();
                let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
                for chunk in &chunks {
                    parser.feed(chunk);
                }
                parser.finish();
                if bulk != streamed {
                    return Err(format!(
                        "StreamingParser diverged from events() for fixture {name} under \
                         chunking {chunking}"
                    ));
                }
            }
        }
        let delivered = std::cell::Cell::new(false);
        let mut parser = StreamingParser::new(|_: OwnedEvent| delivered.set(true));
        parser.feed(b"complete\n\x1b[1");
        assert_streaming_parser_is_incremental("ansi", delivered.get())
    };
    assert_or_known_failure("ansi", "streaming_parser", check());
}

#[test]
fn ansi_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let check = || {
        for (name, input) in inputs() {
            let built = AnsiDoc::parse(&input).0.emit();
            let mut writer = Writer::new(Vec::<u8>::new());
            for event in AnsiDoc::events(&input) {
                writer.write_event(event);
            }
            let streamed = writer.finish();
            if built != streamed {
                return Err(format!(
                    "streaming Writer diverged from emit() for fixture {name}:\n  emit():  \
                     {:?}\n  Writer:  {:?}",
                    String::from_utf8_lossy(&built),
                    String::from_utf8_lossy(&streamed)
                ));
            }
        }
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut writer = Writer::new(ObservableSink(observed.clone()));
        writer.write_event(Event::Text {
            text: "Hello world".into(),
            style: Style::default(),
        });
        if observed.borrow().is_empty() {
            return Err("Writer wrote nothing to the sink before finish()".to_string());
        }
        writer.finish();
        Ok(())
    };
    assert_or_known_failure("ansi", "streaming_writer", check());
}
