#![no_main]

//! The rescribe adapter of docbook-fmt: neither direction may panic, also
//! on its own output.

use docbook_fmt::rescribe::{emit, parse, parse_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(first) = parse_bytes(data) else { return };
    let Ok(written) = emit(&first.value) else {
        return;
    };
    let _ = parse_bytes(&written.value);
    if let Ok(text) = std::str::from_utf8(data)
        && let Ok(doc) = parse(text)
    {
        let _ = emit(&doc.value);
    }
});
