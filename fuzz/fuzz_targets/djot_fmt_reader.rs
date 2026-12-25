#![no_main]

//! Arbitrary bytes must not panic any reader of djot-fmt, and all three must
//! agree: events fed in chunks equal those of the whole input, and writing them
//! equals emitting the AST.

use djot_fmt::{DjotDoc, Emit, Event, Events, OwnedEvent, Parse, StreamingParser, Writer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (doc, _) = DjotDoc::parse(data);
    let events: Vec<OwnedEvent> = DjotDoc::events(data).map(Event::into_owned).collect();

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    let size = data.first().map_or(1, |&b| b as usize % 16 + 1);
    for chunk in data.chunks(size) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, events, "chunk size {size}");

    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event);
    }
    assert_eq!(
        String::from_utf8_lossy(&writer.finish()),
        String::from_utf8_lossy(&doc.emit())
    );
});
