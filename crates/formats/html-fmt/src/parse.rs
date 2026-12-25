//! `parse()`: builds the tree as html5ever reports it.

use crate::ast::{Diagnostic, HtmlDoc};
use crate::sink::Driver;
use crate::tree::Tree;

const CHUNK: usize = 1 << 16;

/// Parse an HTML document from bytes (UTF-8; invalid sequences become U+FFFD).
///
/// Never fails: malformed input is handled by the recovery rules of the HTML
/// standard and reported as diagnostics.
pub(crate) fn parse(input: &[u8]) -> (HtmlDoc, Vec<Diagnostic>) {
    let mut driver = Driver::new(Tree::default());
    for chunk in input.chunks(CHUNK) {
        driver.feed(chunk);
    }
    finish(driver)
}

pub(crate) fn finish(driver: Driver<Tree>) -> (HtmlDoc, Vec<Diagnostic>) {
    let mut tree = driver.finish();
    let diagnostics = std::mem::take(&mut tree.diagnostics);
    (tree.finish(), diagnostics)
}
