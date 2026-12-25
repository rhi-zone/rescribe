#![no_main]

//! Arbitrary bytes must convert to a Document without a panic. What was read
//! without a warning must survive a round trip through the writer.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(first) = opml_fmt::rescribe::parse_bytes(data) else {
        return;
    };
    let emitted = opml_fmt::rescribe::emit(&first.value).expect("emit");
    let text = String::from_utf8(emitted.value).expect("output is UTF-8");
    let second = opml_fmt::rescribe::parse(&text).expect("reparse");
    if first.warnings.is_empty() {
        assert_eq!(first.value.content, second.value.content, "{text}");
    }
});
