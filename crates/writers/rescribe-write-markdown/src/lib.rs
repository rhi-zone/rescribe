//! Markdown writer for rescribe.
//!
//! Writes everything `rescribe-read-markdown` reads: CommonMark with tables, task
//! lists, strikethrough, front matter, footnotes, definition lists and math. What
//! has no Markdown form keeps its content and gives a warning.

pub mod builder;
mod front_matter;
mod read_back;
pub mod translate;

use rescribe_core::{ConversionResult, Document, EmitError, EmitOptions};

/// Emit a document as Markdown.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as Markdown with options, none of which change the output:
/// the `md:` properties that record how something was written always count.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    Ok(translate::emit(doc, translate::Dialect::Extended))
}
