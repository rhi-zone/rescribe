#![no_main]

//! Arbitrary bytes must convert to a Document without a panic. What was read
//! without a warning must survive a round trip through the writer.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(first) = endnotexml_fmt::rescribe::parse_bytes(data) else {
        return;
    };
    let emitted = endnotexml_fmt::rescribe::emit(&first.value).expect("emit");
    let text = String::from_utf8(emitted.value).expect("output is UTF-8");
    let second = endnotexml_fmt::rescribe::parse(&text).expect("reparse");
    // A document type declaration has to move to the start.
    if first.warnings.is_empty() && !text.contains("<!DOCTYPE") {
        assert_eq!(first.value.content, second.value.content, "{text}");
    }
});
