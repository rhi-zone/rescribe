//! Streaming-API cross-checks for fountain. See
//! `crates/rescribe-fixtures/tests/streaming_apis.rs` for the harness overview.

use crate::common::{find_input, fixtures_root};
use fountain_fmt::{Event, OwnedEvent, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

/// Name and text of every fountain fixture.
fn fixtures() -> Vec<(String, String)> {
    let root = fixtures_root().join("fountain");
    let mut fixtures = Vec::new();
    for entry in std::fs::read_dir(&root).expect("fixtures/fountain dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        fixtures.push((name, input));
    }
    assert!(
        fixtures.len() > 10,
        "expected a substantial number of fountain fixtures, got {}",
        fixtures.len()
    );
    fixtures
}

#[test]
fn fountain_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in fixtures() {
        let (doc, _) = fountain_fmt::parse(&input);
        let mut expected = Vec::new();
        fountain_fmt::visit_events(&doc, |event| expected.push(event));
        let actual: Vec<_> = fountain_fmt::events(&input).collect();
        assert_eq!(
            expected, actual,
            "events() diverged from the AST projection for fixture {name}"
        );
    }
}

#[test]
fn fountain_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in fixtures() {
        let bulk: Vec<Event<'_>> = fountain_fmt::events(&input).collect();
        for (chunking_name, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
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
    assert_or_known_failure("fountain", "streaming_parser", result);
}

#[test]
fn fountain_streaming_writer_matches_builder_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in fixtures() {
        let (doc, _) = fountain_fmt::parse(&input);
        let built = fountain_fmt::build(&doc);

        let mut writer = Writer::new(Vec::<u8>::new());
        for event in fountain_fmt::events(&input) {
            writer.write_event(event);
        }
        let streamed = String::from_utf8(writer.finish()).expect("writer output is UTF-8");
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from build() for fixture {name}:\n  build():  \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
    }

    // No EndDocument: a completed block must reach the sink once the next
    // block starts.
    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
    let mut writer = Writer::new(ObservableSink(observed.clone()));
    writer.write_event(Event::StartDocument);
    writer.write_event(Event::StartAction { forced: false });
    writer.write_event(Event::Text("Hello world".into()));
    writer.write_event(Event::EndAction);
    writer.write_event(Event::StartAction { forced: false });
    let before_finish = observed.borrow().len();
    let _ = writer.finish();
    if before_finish == 0 && result.is_ok() {
        result = Err("Writer held a completed block until finish()".to_string());
    }
    assert_or_known_failure("fountain", "streaming_writer", result);
}
