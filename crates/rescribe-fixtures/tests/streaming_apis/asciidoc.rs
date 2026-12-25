//! Streaming-API cross-checks for asciidoc.

use asciidoc::{Emit as _, Event, Mark, OwnedEvent, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

use crate::common::{find_input, fixtures_root};

/// Name and content of every asciidoc fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("asciidoc");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/asciidoc dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read_to_string(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 50, "found only {} fixtures", inputs.len());
    inputs
}

fn owned_events(input: &str) -> Vec<OwnedEvent> {
    asciidoc::events_str(input).map(Event::into_owned).collect()
}

#[test]
fn asciidoc_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let doc = asciidoc::parse_str(input).0;
        let expected = doc.to_events();
        let actual = owned_events(input);
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() differs from the AST for fixture {name}:\n  AST:      {expected:?}\n  \
             events(): {actual:?}"
        ))
    });
    assert_or_known_failure("asciidoc", "events", result);
}

fn check_streaming_parser() -> Result<(), String> {
    for (name, input) in inputs() {
        let expected = owned_events(&input);
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if streamed != expected {
                return Err(format!(
                    "StreamingParser differs from events() for fixture {name}, chunking \
                     {chunking}:\n  events():        {expected:?}\n  StreamingParser: {streamed:?}"
                ));
            }
        }
    }

    let mut delivered = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| delivered.push(e));
    parser.feed(b"== Hello\n\nUnterminated tail");
    // Dropped without finish(): only what feed() delivered counts.
    drop(parser);
    if !delivered.contains(&Event::EndHeading) {
        return Err(format!(
            "a finished heading wasn't delivered before finish(): {delivered:?}"
        ));
    }
    Ok(())
}

#[test]
fn asciidoc_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("asciidoc", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let doc = asciidoc::parse_str(&input).0;
        let built = String::from_utf8(doc.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in asciidoc::events_str(&input) {
            writer.write_event(event);
        }
        let streamed = String::from_utf8(writer.finish()).expect("output is UTF-8");
        if streamed != built {
            return Err(format!(
                "Writer differs from emit() for fixture {name}:\n  emit(): {built:?}\n  \
                 Writer: {streamed:?}"
            ));
        }
    }

    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
    let mut writer = Writer::new(ObservableSink(observed.clone()));
    for event in [
        Event::StartParagraph { attrs: None },
        Event::StartStrong(Mark::default()),
        Event::Text("Hello".into()),
        Event::EndStrong,
        Event::EndParagraph,
    ] {
        writer.write_event(event);
    }
    if observed.borrow().is_empty() {
        return Err("Writer wrote nothing before finish()".to_owned());
    }
    Ok(())
}

#[test]
fn asciidoc_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("asciidoc", "streaming_writer", check_streaming_writer());
}
