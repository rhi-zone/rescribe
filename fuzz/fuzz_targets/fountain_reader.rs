#![no_main]
//! No input may panic any Fountain reader, and the readers must agree.
use fountain_fmt::{Events, FountainDoc, OwnedEvent, StreamingParser};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let pulled: Vec<_> = FountainDoc::events(data).collect();

    let text = String::from_utf8_lossy(data);
    let (doc, _) = fountain_fmt::parse(&text);
    let mut projected = Vec::new();
    fountain_fmt::visit_events(&doc, |event| projected.push(event));
    assert_eq!(projected, pulled);

    let size = data.first().map_or(1, |b| usize::from(b % 16) + 1);
    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    for chunk in data.chunks(size) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, pulled);

    let _ = fountain_fmt::rescribe::parse(&text);
});
