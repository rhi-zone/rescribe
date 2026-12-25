#![no_main]

//! The readers must not panic, must agree with each other however the input is split, and must
//! give the same tree again for what the writer makes of it.

use jats_fmt::{Event, JatsDoc, OwnedEvent, StreamingParser};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Events as _, Parse as _};

fuzz_target!(|data: &[u8]| {
    let (doc, diagnostics) = JatsDoc::parse(data);
    let events: Vec<OwnedEvent> = JatsDoc::events(data).map(Event::into_owned).collect();
    assert_eq!(jats_fmt::events::events_from_doc(&doc), events);

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    let size = data.first().map_or(1, |b| usize::from(b % 7) + 1);
    for chunk in data.chunks(size) {
        parser.feed(chunk);
    }
    let streamed_diagnostics = parser.finish();
    // Invalid UTF-16 is reported once for each chunk that has some.
    if !matches!(
        data,
        [0xFE, 0xFF, ..] | [0xFF, 0xFE, ..] | [0, ..] | [_, 0, ..]
    ) {
        assert_eq!(streamed_diagnostics, diagnostics);
    }
    assert_eq!(streamed, events);

    let (again, _) = JatsDoc::parse(&doc.emit());
    assert_eq!(doc.strip_spans().nodes, again.strip_spans().nodes);
});
