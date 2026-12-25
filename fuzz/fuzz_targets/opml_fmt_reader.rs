#![no_main]

//! Arbitrary bytes must not make any opml-fmt reader panic, and all readers must
//! agree on them.

use libfuzzer_sys::fuzz_target;
use opml_fmt::{BatchParser, OpmlDoc, OwnedEvent, StreamingParser};
use rescribe_format_api::{Emit as _, Events as _, Parse as _};

fuzz_target!(|data: &[u8]| {
    let Some((&at, data)) = data.split_first() else {
        return;
    };
    let (first, second) = data.split_at(usize::from(at).min(data.len()));

    let (doc, diagnostics) = OpmlDoc::parse(data);
    let events: Vec<OwnedEvent> = OpmlDoc::events(data).map(|e| e.into_owned()).collect();
    assert_eq!(events, opml_fmt::events::events_from_doc(&doc));

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event| streamed.push(event));
    parser.feed(first);
    parser.feed(second);
    assert_eq!(parser.finish(), diagnostics);
    assert_eq!(streamed, events);

    let mut batch = BatchParser::new();
    batch.feed(first);
    batch.feed(second);
    assert_eq!(batch.finish(), (doc.clone(), diagnostics));

    let emitted = doc.emit();
    let (again, _) = OpmlDoc::parse(&emitted);
    // Not every encoding has the U+FFFD that stands for invalid input, and what
    // entities can add to the output is limited by the length of the input.
    if !data.windows(8).any(|w| w == b"encoding") && emitted.len() < 1 << 20 {
        assert_eq!(doc.strip_spans(), again.strip_spans());
    }
});
