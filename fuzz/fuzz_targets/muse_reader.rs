#![no_main]
//! Muse reader no-panic fuzz target.
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = muse_fmt::rescribe::parse(s);
    }
});
