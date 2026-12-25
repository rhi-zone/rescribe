#![no_main]
//! AsciiDoc reader no-panic fuzz target.
//!
//! Feeds arbitrary bytes to the parser, writes the result and converts it to a
//! rescribe Document; none of these may panic.
use asciidoc::{AsciiDoc, Emit as _, Parse as _};
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    let _ = AsciiDoc::parse(data).0.emit();
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = asciidoc::rescribe::parse(s);
    }
});
