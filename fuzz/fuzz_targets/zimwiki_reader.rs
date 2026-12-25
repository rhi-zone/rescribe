#![no_main]
//! Arbitrary bytes must not panic any zimwiki reader, nor writing what was
//! read, and the readers must agree on them.

use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Events, Parse};
use zimwiki::{Event, OwnedEvent, StreamingParser, ZimwikiDoc};

fuzz_target!(|input: (u8, &[u8])| {
    let (chunk_size, data) = input;
    let _ = ZimwikiDoc::parse(data);
    let expected: Vec<OwnedEvent> = ZimwikiDoc::events(data).map(Event::into_owned).collect();
    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|event: OwnedEvent| streamed.push(event));
    for chunk in data.chunks(usize::from(chunk_size) + 1) {
        parser.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, expected);
    if let Ok(text) = std::str::from_utf8(data)
        && let Ok(document) = zimwiki::rescribe::parse(text)
    {
        let _ = zimwiki::rescribe::emit(&document.value);
    }
});
