#![no_main]

//! Arbitrary bytes through the `Document` translation and back: nothing panics, and the output is
//! UTF-8, as it declares.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(result) = tei_fmt::rescribe::parse_bytes(data)
        && let Ok(emitted) = tei_fmt::rescribe::emit(&result.value)
    {
        assert!(std::str::from_utf8(&emitted.value).is_ok());
        let _ = tei_fmt::rescribe::parse_bytes(&emitted.value);
    }
});
