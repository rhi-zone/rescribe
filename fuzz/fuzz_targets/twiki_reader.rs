#![no_main]
//! No input makes the TWiki reader panic, and all three reader APIs agree.
use libfuzzer_sys::fuzz_target;
use twiki::{BatchParser, OwnedEvent, StreamingParser};

fuzz_target!(|data: &[u8]| {
    let whole: Vec<OwnedEvent> = twiki::events(data).map(|e| e.into_owned()).collect();

    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
    let mut batch = BatchParser::new();
    for chunk in data.chunks(7) {
        parser.feed(chunk);
        batch.feed(chunk);
    }
    parser.finish();
    assert_eq!(streamed, whole);

    if let Ok(text) = std::str::from_utf8(data) {
        assert_eq!(batch.finish(), twiki::parse::parse(text));
        let _ = twiki::rescribe::parse(text);
    }
});
