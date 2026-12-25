#![no_main]

//! multimarkdown-fmt no-panic gate.
//!
//! Feeds arbitrary bytes to all three reader APIs. None may panic, and the event
//! APIs must agree.

use libfuzzer_sys::fuzz_target;
use multimarkdown_fmt::{MmdDoc, StreamingParser};
use rescribe_format_api::{Events as _, Parse as _};

fuzz_target!(|data: &[u8]| {
    let _ = MmdDoc::parse(data);

    let events: Vec<_> = MmdDoc::events(data).map(|e| e.into_owned()).collect();
    let mut pushed = Vec::new();
    let mut parser = StreamingParser::new(|event| pushed.push(event));
    let (first, second) = data.split_at(data.len() / 2);
    parser.feed(first);
    parser.feed(second);
    parser.finish();
    assert_eq!(events, pushed);
});
