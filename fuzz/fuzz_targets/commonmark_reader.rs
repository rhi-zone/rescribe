#![no_main]

//! commonmark-fmt on arbitrary input.
//!
//! Neither parsing nor writing may panic, writing what was parsed must give the
//! same document, and the event writer the same bytes as `emit`. Input reaches
//! what the round-trip target's trees can't, such as link definitions between
//! other blocks.

use commonmark_fmt::CmDoc;
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Parse as _};

fuzz_target!(|data: &[u8]| {
    let (doc, _) = CmDoc::parse(data);
    let emitted = doc.emit();
    let (again, _) = CmDoc::parse(&emitted);
    assert_eq!(
        doc.strip_spans(),
        again.strip_spans(),
        "emitted {:?}",
        String::from_utf8_lossy(&emitted),
    );
    if let Some(events) = commonmark_fmt::events(data) {
        let mut writer = commonmark_fmt::Writer::new(Vec::new());
        for event in events {
            writer.write_event(event);
        }
        assert_eq!(writer.finish().unwrap(), emitted);
    }
});
