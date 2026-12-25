//! Checks `docbook-fmt`'s event and streaming APIs against its AST ones, over
//! the docbook fixtures.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

#[test]
fn docbook_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("docbook");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/docbook dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = docbook_fmt::DocBookDoc::parse(&input);
        let expected = docbook_fmt::events::events_from_doc(&doc);
        let actual: Vec<_> = docbook_fmt::DocBookDoc::events(&input)
            .map(|e| e.into_owned())
            .collect();
        checked += 1;
        if expected != actual && result.is_ok() {
            result = Err(format!(
                "events() diverged from events_from_doc(&parse(input)) for fixture {name}:\n  \
                 ast-derived: {expected:?}\n  events():    {actual:?}"
            ));
        }
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of docbook fixtures, got {checked}"
    );
    assert_or_known_failure("docbook", "events", result);
}

#[test]
fn docbook_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("docbook");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/docbook dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let mut events = docbook_fmt::DocBookDoc::events(&input);
        let bulk: Vec<docbook_fmt::OwnedEvent> = events.by_ref().map(|e| e.into_owned()).collect();
        let parsed = docbook_fmt::DocBookDoc::parse(&input);
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                docbook_fmt::StreamingParser::new(|e: docbook_fmt::OwnedEvent| streamed.push(e));
            let mut batch = docbook_fmt::BatchParser::new();
            for chunk in &chunks {
                parser.feed(chunk);
                batch.feed(chunk);
            }
            let diagnostics = parser.finish();
            if (batch.finish() != parsed || diagnostics != events.diagnostics()) && result.is_ok() {
                result = Err(format!(
                    "BatchParser diverged from parse(), or the diagnostics did, for fixture \
                     {name} under chunking {chunking_name}"
                ));
            }
            if bulk != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}"
                ));
            }
        }

        if input.len() > 32 && !bulk.is_empty() {
            let mid = input.len() / 2;
            let mut delivered: Vec<docbook_fmt::OwnedEvent> = Vec::new();
            let mut parser = docbook_fmt::StreamingParser::new(|e| delivered.push(e));
            parser.feed(&input[..mid]);
            if delivered.is_empty() && result.is_ok() {
                result = Err(format!(
                    "StreamingParser delivered zero events to the handler after feed() with \
                     half of fixture {name} ({mid} bytes) and before finish()"
                ));
            }
        }
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of docbook fixtures, got {checked}"
    );
    assert_or_known_failure("docbook", "streaming_parser", result);
}

#[test]
fn docbook_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("docbook");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/docbook dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = docbook_fmt::DocBookDoc::parse(&input);
        let built = doc.emit();

        let mut w = docbook_fmt::Writer::new(Vec::<u8>::new());
        for e in docbook_fmt::DocBookDoc::events(&input) {
            w.write_event(e);
        }
        let streamed = w.finish();

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}"
            ));
        }
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of docbook fixtures, got {checked}"
    );

    if result.is_ok() {
        use std::borrow::Cow;
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = docbook_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(docbook_fmt::Event::StartElement {
            name: Cow::Borrowed("para"),
            attrs: vec![],
        });
        w.write_event(docbook_fmt::Event::Text(Cow::Borrowed("Hello world")));
        w.write_event(docbook_fmt::Event::EndElement {
            name: Cow::Borrowed("para"),
        });
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote zero bytes to the sink before finish() for a complete \
                 StartElement/Text/EndElement sequence"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("docbook", "streaming_writer", result);
}
