#![no_main]

//! No input makes the Markua readers panic, and all of them agree: events
//! written back give what the tree does, and chunks give the events of the
//! whole input.

use libfuzzer_sys::fuzz_target;
use markua::{Emit, Events, MarkuaDoc, OwnedMarkuaEvent, Parse, StreamingParser, Writer};

fuzz_target!(|data: &[u8]| {
    let (doc, _) = MarkuaDoc::parse(data);
    let events: Vec<OwnedMarkuaEvent> = MarkuaDoc::events(data)
        .map(|event| event.into_owned())
        .collect();

    let mut chunked = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedMarkuaEvent| chunked.push(event));
    for chunk in data.chunks(3) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(chunked, events);

    let mut writer = Writer::new(Vec::new());
    for event in events {
        writer.write_event(event);
    }
    assert_eq!(writer.finish(), doc.emit());

    if let Ok(input) = std::str::from_utf8(data) {
        let _ = markua::rescribe::parse(input);
    }
});
