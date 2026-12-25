#![no_main]
//! txt2tags reader no-panic fuzz target.
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = t2t::rescribe::parse(s);
        // Without a blank first line, three lines go to the header.
        let _ = t2t::rescribe::parse(&format!("\n{s}"));
    }
});
