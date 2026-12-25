#![no_main]

use html_fmt::{Emit, Event, Events, HtmlDoc, OwnedEvent, Parse, StreamingParser, Writer};
use libfuzzer_sys::fuzz_target;

// The first byte is the chunk size for the streaming parser.
fuzz_target!(|data: &[u8]| {
    let Some((&size, input)) = data.split_first() else {
        return;
    };
    let (doc, _) = HtmlDoc::parse(input);

    let mut has_late_attrs = false;
    let mut writer = Writer::new(Vec::new());
    for event in HtmlDoc::events(input) {
        has_late_attrs |= matches!(event, Event::AttrsAdded { .. });
        writer.write_event(event);
    }
    let written = writer.finish();
    let emitted = doc.emit();
    if has_late_attrs {
        // They are written as a second tag, which the parser merges again.
        let from_writer = HtmlDoc::parse(&written).0.strip_spans();
        let from_emit = HtmlDoc::parse(&emitted).0.strip_spans();
        assert_eq!(from_writer, from_emit, "Writer and emit() differ");
    } else {
        assert_eq!(written, emitted, "Writer and emit() differ");
    }

    let from_events = html_fmt::collect_doc(HtmlDoc::events(input));
    assert_eq!(from_events, doc, "events() and parse() differ");

    let mut events: Vec<OwnedEvent> = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| events.push(event));
    for chunk in input.chunks(usize::from(size).max(1)) {
        parser.feed(chunk);
    }
    parser.finish();
    let streamed = html_fmt::collect_doc(events);
    assert_eq!(streamed, doc, "StreamingParser and parse() differ");

    if let Ok(text) = std::str::from_utf8(input) {
        let _ = html_fmt::rescribe::parse(text);
    }
});
