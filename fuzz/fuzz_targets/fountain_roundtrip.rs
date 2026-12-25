#![no_main]
//! Emitting any document must give text that parses back to it. Inputs are lines
//! assembled from markers and arbitrary text, so that lines whose meaning
//! depends on their neighbors come up often.
use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Line {
    prefix: u8,
    text: String,
    suffix: u8,
    crlf: bool,
}

const PREFIXES: &[&str] = &[
    "", "", "  ", "\t", ".", "!", "@", ">", "~", "#", "=", "===", "(", "[[", "/*", "*/", "*", "**",
    "_", "\\", "INT. ", "JOHN", "Title: ", "CUT TO:",
];
const SUFFIXES: &[&str] = &[
    "",
    "",
    " ",
    "<",
    "< [[n]]",
    "^",
    ")",
    "]]",
    "*/",
    "*",
    "**",
    "_",
    "#1#",
    "#1# [[n]]",
    "^ [[n]]",
    " TO:",
    " TO: [[n]]",
];

fuzz_target!(|lines: Vec<Line>| {
    let mut input = String::new();
    for line in &lines {
        input.push_str(PREFIXES[usize::from(line.prefix) % PREFIXES.len()]);
        input.push_str(&line.text);
        input.push_str(SUFFIXES[usize::from(line.suffix) % SUFFIXES.len()]);
        input.push_str(if line.crlf { "\r\n" } else { "\n" });
    }
    let (doc, _) = fountain_fmt::parse(&input);
    let emitted = fountain_fmt::build(&doc);
    let (again, _) = fountain_fmt::parse(&emitted);
    assert_eq!(
        doc.strip_spans(),
        again.strip_spans(),
        "emitted {emitted:?}"
    );
});
