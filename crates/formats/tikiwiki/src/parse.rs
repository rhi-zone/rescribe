//! Tree parser.

use rescribe_format_api::Diagnostic;

use crate::ast::TikiwikiDoc;
use crate::block::Driver;
use crate::decode::decode;
use crate::scan::Window;
use crate::tree::TreeBuilder;

/// Parse a TikiWiki string into a [`TikiwikiDoc`].
pub fn parse(input: &str) -> (TikiwikiDoc, Vec<Diagnostic>) {
    let mut driver = Driver::new();
    let mut builder = TreeBuilder::default();
    let window = Window {
        text: input,
        base: 0,
    };
    while driver.step(window, true, &mut builder) {}
    builder.finish(input.len())
}

/// Like [`parse`]. Invalid UTF-8 is replaced by U+FFFD, with a diagnostic;
/// spans are offsets into `input` all the same.
pub fn parse_bytes(input: &[u8]) -> (TikiwikiDoc, Vec<Diagnostic>) {
    let (text, repairs) = decode(input);
    let mut parsed = parse(&text);
    repairs.apply(&mut parsed);
    parsed
}
