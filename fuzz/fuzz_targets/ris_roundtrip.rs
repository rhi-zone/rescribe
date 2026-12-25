#![no_main]
//! RIS roundtrip fuzz target.
//!
//! Direction: arbitrary RisDoc → emit → parse → strip_spans → assert equal
//!
//! Values are single lines: blank lines at the end of a value and continuation
//! lines that look like tags are not representable.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use ris::{LineEnding, RisDoc, RisEntry};

static TAGS: &[&str] = &[
    "TI", "AU", "AB", "PY", "JO", "VL", "IS", "SP", "EP", "DO", "UR", "KW", "PB", "CY", "Q9",
];
static TYPES: &[&str] = &[
    "JOUR", "BOOK", "CHAP", "CONF", "THES", "RPRT", "ELEC", "NEWS", "PAMP", "",
];

#[derive(Arbitrary, Debug)]
struct FuzzEntry {
    entry_type: u8,
    fields: Vec<(u8, String)>,
}

fuzz_target!(|input: (bool, u8, Vec<FuzzEntry>)| {
    let (bom, line_ending, entries) = input;
    let mut doc = RisDoc {
        bom,
        line_ending: match line_ending % 3 {
            0 => LineEnding::Lf,
            1 => LineEnding::CrLf,
            _ => LineEnding::Cr,
        },
        ..RisDoc::default()
    };
    for fuzz_entry in entries {
        let mut entry = RisEntry::new(TYPES[usize::from(fuzz_entry.entry_type) % TYPES.len()]);
        for (tag, value) in fuzz_entry.fields {
            let tag = TAGS[usize::from(tag) % TAGS.len()];
            entry.add_field(tag, &value.replace(['\r', '\n'], " "));
        }
        doc.entries.push(entry);
    }
    // The line ending is taken from the first line, which an empty document
    // does not have.
    if doc.entries.is_empty() {
        doc.line_ending = LineEnding::Lf;
    }
    let text = ris::emit(&doc);
    let parsed = ris::parse(&text).0.strip_spans();
    assert_eq!(doc, parsed, "emitted: {text:?}");
});
