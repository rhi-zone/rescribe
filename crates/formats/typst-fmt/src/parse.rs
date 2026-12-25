//! AST reader.

use crate::ast::{Diagnostic, TypstDoc};
use crate::build::TreeBuilder;
use crate::walk::Walker;

/// Parse Typst source. Syntax errors are reported as [`Diagnostic`]s, and the
/// source they affect is kept as text.
pub fn parse_str(input: &str) -> (TypstDoc, Vec<Diagnostic>) {
    run(Walker::new(input))
}

pub(crate) fn parse_bytes(input: &[u8]) -> (TypstDoc, Vec<Diagnostic>) {
    run(Walker::from_bytes(input))
}

fn run(mut walker: Walker<'_>) -> (TypstDoc, Vec<Diagnostic>) {
    let diagnostics = walker.diagnostics();
    let mut builder = TreeBuilder::default();
    while walker.step(&mut builder) {}
    (builder.finish(), diagnostics)
}
