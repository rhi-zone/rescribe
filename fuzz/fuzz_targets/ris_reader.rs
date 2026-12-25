#![no_main]
//! RIS reader no-panic fuzz target.
//!
//! Feed arbitrary bytes to the RIS parser; assert it never panics.
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    let _ = ris::parse(data);
});
