//! Streaming-API cross-checks for html.

#[allow(unused_imports)]
use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
#[allow(unused_imports)]
use rescribe_fixtures::streaming_harness::{
    CAPABILITIES, NOT_YET_AUDITED, ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
#[allow(unused_imports)]
use rescribe_format_api::{Emit, Events, Handler, Parse, StreamingParse, StreamingWrite};
#[allow(unused_imports)]
use std::path::{Path, PathBuf};

// Nodes misplaced in a table are reported out of document order, and misnested
// end tags are reported as corrections, so events are compared by the tree
// `collect_doc` builds from them and not with a walk over the AST.

/// `events()` describes the tree that `parse()` returns.
#[test]
fn html_events_incremental_matches_parse_over_all_fixtures() {
    let root = fixtures_root().join("html");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/html dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc1, _) = html_fmt::HtmlDoc::parse(&input);
        let evts: Vec<_> = html_fmt::HtmlDoc::events(&input).collect();
        let doc2 = html_fmt::collect_doc(evts);

        checked += 1;
        if doc1.strip_spans() != doc2.strip_spans() && result.is_ok() {
            result = Err(format!(
                "incremental events() did not reconstruct the same tree as parse() for fixture \
                 {}",
                path.display(),
            ));
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of html fixtures, got {checked}"
    );
    assert_or_known_failure("html", "events", result);
}

/// `StreamingParser` describes the same tree as `events()` for every chunking.
/// The events themselves can differ: text is split at chunk boundaries.
#[test]
fn html_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("html");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/html dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let bulk_doc = html_fmt::collect_doc(html_fmt::HtmlDoc::events(&input));
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                html_fmt::StreamingParser::new(|e: html_fmt::OwnedEvent| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            let streamed_doc = html_fmt::collect_doc(streamed);
            assert_eq!(
                bulk_doc.strip_spans(),
                streamed_doc.strip_spans(),
                "StreamingParser reconstructed a different tree than events() for fixture {} \
                 under chunking {chunking_name}",
                path.display()
            );
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of html fixtures, got {checked}"
    );
}

/// `feed()` delivers events before `finish()` is called.
#[test]
fn html_streaming_parser_feed_is_incremental() {
    let delivered = std::rc::Rc::new(std::cell::RefCell::new(Vec::<html_fmt::OwnedEvent>::new()));
    let delivered_for_handler = delivered.clone();
    let mut parser = html_fmt::StreamingParser::new(move |e: html_fmt::OwnedEvent| {
        delivered_for_handler.borrow_mut().push(e)
    });
    parser.feed(b"<html><body><p>hello world, this element is deliberately left unclosed");
    let delivered_before_finish = !delivered.borrow().is_empty();
    parser.finish();
    assert_streaming_parser_is_incremental("html", delivered_before_finish).unwrap();
}

/// `Writer` produces the same document as `emit()`, and writes before `finish()`.
#[test]
fn html_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("html");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/html dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _) = html_fmt::HtmlDoc::parse(&input);
        let built = doc.emit();

        let mut w = html_fmt::Writer::new(Vec::<u8>::new());
        let mut has_late_attrs = false;
        for e in html_fmt::HtmlDoc::events(&input) {
            has_late_attrs |= matches!(e, html_fmt::Event::AttrsAdded { .. });
            w.write_event(e);
        }
        let streamed = w.finish();
        // Attributes for a start tag that is already written come out as a
        // second tag, which the parser merges again.
        let is_same = if has_late_attrs {
            html_fmt::HtmlDoc::parse(&streamed).0.strip_spans() == doc.strip_spans()
        } else {
            built == streamed
        };

        checked += 1;
        if !is_same && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {}:\n  emit():  {}\n  \
                 Writer: {}",
                path.display(),
                String::from_utf8_lossy(&built),
                String::from_utf8_lossy(&streamed),
            ));
        }
    }
    assert!(
        checked > 50,
        "expected to check a substantial number of html fixtures, got {checked}"
    );
    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = html_fmt::Writer::new(ObservableSink(observed.clone()));
        let mut events: Vec<_> =
            html_fmt::HtmlDoc::events(b"<!DOCTYPE html><body><p>one</p><p>two</p>").collect();
        // Without the ends of body and html, the document is unfinished.
        events.truncate(events.len() - 2);
        for e in events {
            w.write_event(e);
        }
        if !observed.borrow().windows(10).any(|b| b == b"<p>one</p>") {
            result = Err("Writer had not written a finished paragraph before finish()".into());
        }
        let _ = w.finish();
    }
    assert_or_known_failure("html", "streaming_writer", result);
}
