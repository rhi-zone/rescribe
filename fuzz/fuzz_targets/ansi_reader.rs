#![no_main]

//! ANSI no-panic fuzz gate, which also checks that arbitrary bytes round-trip
//! and that the three reader APIs agree on them.

use ansi_fmt::{AnsiDoc, OwnedEvent, StreamingParser};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit, Events, Parse};

fuzz_target!(|data: &[u8]| {
    let (doc, _) = AnsiDoc::parse(data);
    let (again, _) = AnsiDoc::parse(&doc.emit());
    assert_eq!(doc.strip_spans(), again.strip_spans());

    let events: Vec<OwnedEvent> = AnsiDoc::events(data).map(|e| e.into_owned()).collect();
    let from_ast: Vec<_> = doc.nodes.iter().map(|n| n.as_event()).collect();
    assert_eq!(events, from_ast);

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|e| streamed.push(e));
    for chunk in data.chunks(3) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(events, streamed);

    if let Ok(s) = std::str::from_utf8(data) {
        let _ = ansi_fmt::rescribe::parse(s);
    }
});
