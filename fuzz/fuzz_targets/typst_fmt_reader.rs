#![no_main]

//! No reader panics on arbitrary bytes, and all three agree.

use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Events, Parse};
use typst_fmt::{Event, StreamingParser, TypstDoc, collect_doc, events_from_doc};

fuzz_target!(|data: &[u8]| {
    let (doc, _) = TypstDoc::parse(data);
    let events: Vec<Event<'_>> = TypstDoc::events(data).collect();
    assert_eq!(events, events_from_doc(&doc));
    assert_eq!(collect_doc(events.iter().cloned()), doc.strip_spans());

    let mut streamed: Vec<Event<'static>> = Vec::new();
    let mut parser = StreamingParser::new(|event: Event<'static>| streamed.push(event));
    let (first, second) = data.split_at(data.len() / 2);
    parser.feed(first);
    parser.feed(second);
    let _ = parser.finish();
    assert_eq!(streamed, events);
});
