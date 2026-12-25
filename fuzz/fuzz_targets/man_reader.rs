#![no_main]
//! No input makes the reader panic, and what it reads survives being written.
use libfuzzer_sys::fuzz_target;
use man_fmt::ManDoc;

fuzz_target!(|data: &[u8]| {
    let doc: ManDoc = man_fmt::parse_bytes(data).0.strip_spans();
    let again = man_fmt::parse_bytes(&man_fmt::emit(&doc)).0.strip_spans();
    assert_eq!(doc, again);

    let mut events = Vec::new();
    let mut parser = man_fmt::StreamingParser::new(|event| events.push(event));
    data.chunks(7).for_each(|chunk| parser.feed(chunk));
    parser.finish();
    assert!(
        man_fmt::events(data)
            .map(|event| event.into_owned())
            .eq(events)
    );

    if let Ok(text) = std::str::from_utf8(data) {
        let _ = man_fmt::rescribe::parse(text);
    }
});
