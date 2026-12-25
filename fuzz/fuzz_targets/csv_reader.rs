#![no_main]
//! CSV reader no-panic fuzz target.
//!
//! Feed arbitrary bytes to the CSV parser; assert it never panics.
use libfuzzer_sys::fuzz_target;
fuzz_target!(|data: &[u8]| {
    let _ = csv_fmt::parse(data);
});
