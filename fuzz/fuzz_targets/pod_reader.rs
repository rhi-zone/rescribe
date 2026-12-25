#![no_main]

//! Arbitrary bytes must parse without panicking, to a tree that survives being
//! written and parsed again, and to the same events in chunks as in one piece.

use libfuzzer_sys::fuzz_target;
use pod_fmt::{Emit, Event, Events, OwnedEvent, Parse, PodDoc, StreamingParser};

fuzz_target!(|data: &[u8]| {
    let doc = PodDoc::parse(data).0.strip_spans();
    let emitted = doc.emit();
    assert_eq!(PodDoc::parse(&emitted).0.strip_spans(), doc);

    let events: Vec<OwnedEvent> = PodDoc::events(data).map(Event::into_owned).collect();
    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    for chunk in data.chunks(7) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, events);
});
