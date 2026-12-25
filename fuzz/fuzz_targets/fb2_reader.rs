#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = fb2_fmt::rescribe::parse_bytes(data);
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = fb2_fmt::rescribe::parse(s);
    }
});
