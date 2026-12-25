#![no_main]
//! MultiMarkdown reader fuzz gate: no input may make it panic.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = multimarkdown_fmt::rescribe::parse(s);
    }
});
