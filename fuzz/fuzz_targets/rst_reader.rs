#![no_main]

//! RST reader no-panic fuzz target.
//!
//! Feeds arbitrary bytes into every RST reader. None may panic, and the
//! chunk-fed parser must report the same events as the iterator.

use libfuzzer_sys::fuzz_target;
use rst_fmt::{EventIter, OwnedEvent, StreamingParser};

fuzz_target!(|data: &[u8]| {
    let whole: Vec<OwnedEvent> = EventIter::new(data).map(|e| e.into_owned()).collect();
    for size in [1, 7] {
        let mut chunked = Vec::new();
        let mut parser = StreamingParser::new(|e: OwnedEvent| chunked.push(e));
        for chunk in data.chunks(size) {
            parser.feed(chunk);
        }
        parser.finish();
        assert_eq!(whole, chunked);
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = rst_fmt::rescribe::parse(s);
    }
});
