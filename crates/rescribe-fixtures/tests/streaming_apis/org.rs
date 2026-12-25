//! Streaming API cross-checks for org-fmt. The harness overview is in
//! `streaming_apis.rs`.

use crate::common::{find_input, fixtures_root};
use org_fmt::OwnedEvent;
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Parse};

/// `events()` must give the events of the tree `parse()` builds.
#[test]
fn org_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("org");
    let mut checked = 0;
    let mut failures: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&root).expect("fixtures/org dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = org_fmt::OrgDoc::parse(input.as_bytes());
        let expected: Vec<OwnedEvent> = doc.ast_events().map(org_fmt::Event::into_owned).collect();
        let actual: Vec<OwnedEvent> = org_fmt::events(&input)
            .map(org_fmt::Event::into_owned)
            .collect();
        // A coverage floor, not a pass counter.
        checked += 1;
        if expected != actual {
            let first_div = expected
                .iter()
                .zip(actual.iter())
                .position(|(e, a)| e != a)
                .unwrap_or(expected.len().min(actual.len()));
            let lo = first_div.saturating_sub(3);
            failures.push(format!(
                "{}: first divergence at event #{first_div} \
                 (expected len {}, actual len {})\n  expected: {:?}\n  actual:   {:?}",
                path.file_name().unwrap().to_string_lossy(),
                expected.len(),
                actual.len(),
                &expected[lo..expected.len().min(first_div + 4)],
                &actual[lo..actual.len().min(first_div + 4)],
            ));
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of org fixtures, got {checked}"
    );
    assert!(
        failures.is_empty(),
        "events() diverged from the AST projection for {}/{checked} org fixtures:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// `StreamingParser` fed an org fixture under an adversarial chunking must
/// deliver the same event sequence `events()` delivers over the whole input.
#[test]
fn org_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("org");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/org dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let Ok(input_str) = std::str::from_utf8(&input) else {
            continue;
        };
        let bulk: Vec<org_fmt::OwnedEvent> = org_fmt::events(input_str)
            .map(org_fmt::Event::into_owned)
            .collect();
        // A coverage floor, not a pass counter.
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                org_fmt::StreamingParser::new(|e: org_fmt::OwnedEvent| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if bulk != streamed {
                if result.is_ok() {
                    result = Err(format!(
                        "StreamingParser diverged from events() for fixture {name} under \
                         chunking {chunking_name}:\n  events():         {bulk:?}\n  \
                         StreamingParser: {streamed:?}"
                    ));
                }
                break;
            }
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of org fixtures, got {checked}"
    );
    assert_or_known_failure("org", "streaming_parser", result);
}

/// The streaming `Writer` driven with `events(input)` must produce the bytes
/// `emit` does for the tree `parse(input)` returns, and must hand bytes to the
/// sink before `finish()`.
#[test]
fn org_streaming_writer_matches_builder_over_all_fixtures() {
    let root = fixtures_root().join("org");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/org dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _) = org_fmt::OrgDoc::parse(input.as_bytes());
        let built = String::from_utf8(doc.emit()).expect("org-fmt emits valid UTF-8");

        let mut w = org_fmt::Writer::new(Vec::<u8>::new());
        for e in org_fmt::events(&input) {
            w.write_event(e.into_owned());
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");

        checked += 1;
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {}:\n  emit():  \
                 {built:?}\n  Writer(): {streamed:?}",
                path.display()
            ));
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of org fixtures, got {checked}"
    );

    // Equal output does not show that the writer streams, so check that complete
    // events reach the sink before `finish()`.
    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = org_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(org_fmt::OwnedEvent::StartHeading {
            level: 1,
            todo: None,
            priority: None,
            commented: false,
            tags: vec![],
        });
        w.write_event(org_fmt::OwnedEvent::Text("Hello".to_string().into()));
        w.write_event(org_fmt::OwnedEvent::EndHeading);
        w.write_event(org_fmt::OwnedEvent::StartParagraph);
        w.write_event(org_fmt::OwnedEvent::Text("World".to_string().into()));
        w.write_event(org_fmt::OwnedEvent::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote nothing to the sink for a complete heading and paragraph before finish()"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("org", "streaming_writer", result);
}
