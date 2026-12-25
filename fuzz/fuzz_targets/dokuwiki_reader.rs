#![no_main]

use dokuwiki::{DokuwikiDoc, Emit, Events, OwnedEvent, Parse, StreamingParser, Writer};
use libfuzzer_sys::fuzz_target;

// The first byte is the chunk size for the streaming parser.
fuzz_target!(|data: &[u8]| {
    let Some((&size, input)) = data.split_first() else {
        return;
    };
    let (doc, _) = DokuwikiDoc::parse(input);
    let events: Vec<OwnedEvent> = DokuwikiDoc::events(input)
        .map(|event| event.into_owned())
        .collect();

    let mut streamed: Vec<OwnedEvent> = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    for chunk in input.chunks(usize::from(size).max(1)) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, events, "StreamingParser and events() differ");

    let emitted = doc.emit();
    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event);
    }
    assert_eq!(writer.finish(), emitted, "Writer and emit() differ");

    let (again, _) = DokuwikiDoc::parse(&emitted);
    assert_eq!(
        again.strip_spans(),
        doc.strip_spans(),
        "emitted as {:?}",
        String::from_utf8_lossy(&emitted)
    );
});
