//! GFM (GitHub Flavored Markdown) writer for rescribe.
//!
//! Writes CommonMark with tables, task lists and strikethrough. Anything else,
//! such as footnotes and math, keeps its content and gives a warning.

use rescribe_core::{ConversionResult, Document, EmitError, EmitOptions};
use rescribe_write_markdown::translate::{self, Dialect};

/// Emit a document as GFM.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as GFM with options, none of which change the output.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    Ok(translate::emit(doc, Dialect::Gfm))
}
