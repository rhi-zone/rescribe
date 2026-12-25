//! Streaming-API cross-checks for fb2.

use std::cell::RefCell;
use std::rc::Rc;

use fb2_fmt::{FictionBook, OwnedEvent, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};

/// The name and input of every fb2 fixture.
fn inputs() -> Vec<(String, Vec<u8>)> {
    let inputs: Vec<_> = std::fs::read_dir(fixtures_root().join("fb2"))
        .expect("fixtures/fb2 dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(
        inputs.len() > 10,
        "expected a substantial number of fb2 fixtures, got {}",
        inputs.len()
    );
    inputs
}

#[test]
fn fb2_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let (book, _) = FictionBook::parse(input);
        let expected: Vec<_> = book.to_events().collect();
        let actual: Vec<_> = FictionBook::events(input).collect();
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() diverged from the AST projection for fixture {name}:\n  ast-derived: \
             {expected:?}\n  events():    {actual:?}"
        ))
    });
    assert_or_known_failure("fb2", "events", result);
}

#[test]
fn fb2_streaming_parser_matches_events_and_is_incremental() {
    let mut result = inputs().iter().try_for_each(|(name, input)| {
        let bulk: Vec<_> = FictionBook::events(input).collect();
        for (chunking, chunks) in adversarial_chunkings(input) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed {
                return Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking}"
                ));
            }
        }
        Ok(())
    });

    if result.is_ok() {
        let mut delivered = 0;
        let mut parser = StreamingParser::new(|_: OwnedEvent| delivered += 1);
        parser.feed(b"<FictionBook><body><section><p>Hello</p>");
        // Ends the parser's borrow without `finish`, which would deliver the rest.
        drop(parser);
        result = assert_streaming_parser_is_incremental("fb2", delivered > 0);
    }
    assert_or_known_failure("fb2", "streaming_parser", result);
}

#[test]
fn fb2_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let built = FictionBook::parse(input).0.emit();

        let written = Rc::new(RefCell::new(Vec::new()));
        let mut writer = Writer::new(ObservableSink(Rc::clone(&written)));
        for event in FictionBook::events(input) {
            writer.write_event(event).expect("write_event");
        }
        let before_finish = written.borrow().len();
        writer.finish().expect("Writer::finish");

        if *written.borrow() != built {
            return Err(format!(
                "streaming Writer diverged from emit() for fixture {name}"
            ));
        }
        // Every document ends with an end tag, which nothing can hold back.
        if before_finish != built.len() {
            return Err(format!(
                "streaming Writer held back {} bytes until finish() for fixture {name}",
                built.len() - before_finish
            ));
        }
        Ok(())
    });
    assert_or_known_failure("fb2", "streaming_writer", result);
}
