//! The tree reader.

use crate::ast::{Diagnostic, TeiDoc};
use crate::machine::Machine;
use crate::tree::TreeBuilder;
use crate::utf16::Utf16;

pub(crate) fn parse(input: &[u8]) -> (TeiDoc, Vec<Diagnostic>) {
    match Utf16::detect(input) {
        Some((converter, mark)) => {
            let (machine, text) = Machine::for_utf16(converter, &input[mark..]);
            build(&text, machine, input.len())
        }
        None => build(input, Machine::default(), input.len()),
    }
}

/// Parse a document that is already decoded, so that the encoding its XML declaration names says
/// nothing about `input`. Writing the document encodes it as the declaration says.
pub fn parse_str(input: &str) -> (TeiDoc, Vec<Diagnostic>) {
    build(input.as_bytes(), Machine::for_decoded_input(), input.len())
}

fn build(input: &[u8], mut machine: Machine, len: usize) -> (TeiDoc, Vec<Diagnostic>) {
    let mut tree = TreeBuilder::default();
    while machine.step(input, true, &mut tree) {}
    (tree.finish(len), machine.diagnostics)
}
