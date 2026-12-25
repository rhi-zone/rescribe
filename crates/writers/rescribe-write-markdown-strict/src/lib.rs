//! Strict Markdown writer for rescribe.
//!
//! Writes Markdown without extensions: code blocks are indented, and tables,
//! strikethrough, footnotes and the like keep their content and give a warning.

use rescribe_core::{ConversionResult, Document, EmitError, EmitOptions};
use rescribe_write_markdown::translate::{self, Dialect};

/// Emit a document as strict Markdown.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as strict Markdown with options, none of which change the output.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    Ok(translate::emit(doc, Dialect::Strict))
}
