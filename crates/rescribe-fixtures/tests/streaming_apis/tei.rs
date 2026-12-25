//! Checks that tei-fmt's streaming readers and writer agree with its tree reader and writer.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

#[test]
fn tei_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("tei");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/tei dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = tei_fmt::TeiDoc::parse(&input);
        let expected = tei_fmt::events::events_from_doc(&doc);
        let actual: Vec<_> = tei_fmt::TeiDoc::events(&input)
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
        "expected to check a substantial number of tei fixtures, got {checked}"
    );
    assert_or_known_failure("tei", "events", result);
}

#[test]
fn tei_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("tei");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/tei dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let bulk: Vec<tei_fmt::OwnedEvent> = tei_fmt::TeiDoc::events(&input)
            .map(|e| e.into_owned())
            .collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                tei_fmt::StreamingParser::new(|e: tei_fmt::OwnedEvent| streamed.push(e));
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

        if input.len() > 32 && !bulk.is_empty() {
            let mid = input.len() / 2;
            let mut delivered: Vec<tei_fmt::OwnedEvent> = Vec::new();
            let mut parser = tei_fmt::StreamingParser::new(|e| delivered.push(e));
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
        "expected to check a substantial number of tei fixtures, got {checked}"
    );
    assert_or_known_failure("tei", "streaming_parser", result);
}

#[test]
fn tei_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("tei");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/tei dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = tei_fmt::TeiDoc::parse(&input);
        let built = doc.emit();

        let mut w = tei_fmt::Writer::new(Vec::<u8>::new());
        for e in tei_fmt::TeiDoc::events(&input) {
            w.write_event(e).expect("write to a Vec");
        }
        let streamed = w.finish();

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from build() for fixture {name}"
            ));
        }
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of tei fixtures, got {checked}"
    );

    if result.is_ok() {
        use std::borrow::Cow;
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = tei_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(tei_fmt::Event::StartElement {
            name: Cow::Borrowed("p"),
            attrs: vec![],
        })
        .expect("write to the sink");
        w.write_event(tei_fmt::Event::Text(Cow::Borrowed("Hello world")))
            .expect("write to the sink");
        w.write_event(tei_fmt::Event::EndElement {
            name: Cow::Borrowed("p"),
        })
        .expect("write to the sink");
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
    assert_or_known_failure("tei", "streaming_writer", result);
}
