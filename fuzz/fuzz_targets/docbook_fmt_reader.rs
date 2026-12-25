#![no_main]

//! docbook-fmt on arbitrary bytes: no reader may panic, all three must agree,
//! and what was read must survive being written.

use docbook_fmt::{DocBookDoc, Event, OwnedEvent, StreamingParser};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Events as _, Parse as _};

fuzz_target!(|data: &[u8]| {
    let (doc, diagnostics) = DocBookDoc::parse(data);

    let events: Vec<OwnedEvent> = DocBookDoc::events(data).map(Event::into_owned).collect();
    assert_eq!(docbook_fmt::events::events_from_doc(&doc), events);

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
    let size = data.first().map_or(1, |b| usize::from(b % 16) + 1);
    for chunk in data.chunks(size) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, events);

    // The writers use the declared encoding, so a document that isn't in it
    // changes.
    if diagnostics.iter().any(|d| d.code == "docbook::encoding") {
        return;
    }
    let (again, _) = DocBookDoc::parse(&doc.emit());
    assert_eq!(again.strip_spans(), doc.strip_spans());
});
