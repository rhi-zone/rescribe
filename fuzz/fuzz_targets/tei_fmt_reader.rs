#![no_main]

//! Arbitrary bytes: no reader panics, all of them agree wherever the input is split, and what is
//! written reads back as the same tree.

use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Events as _, Parse as _};
use tei_fmt::events::events_from_doc;
use tei_fmt::{Event, OwnedEvent, StreamingParser, TeiDoc};

fuzz_target!(|data: &[u8]| {
    let (doc, _) = TeiDoc::parse(data);
    let events: Vec<OwnedEvent> = TeiDoc::events(data).map(Event::into_owned).collect();
    assert_eq!(events, events_from_doc(&doc));

    let size = data.first().map_or(1, |&b| usize::from(b) % 16 + 1);
    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
    for chunk in data.chunks(size) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, events);

    let (again, _) = TeiDoc::parse(&doc.emit());
    // The encoding declared may change: some can't be written, or not with these characters.
    assert_eq!(again.strip_spans().nodes, doc.strip_spans().nodes);
});
