//! CommonMark writer for rescribe.
//!
//! Writes everything `rescribe-read-commonmark` reads, which is CommonMark with
//! extensions: tables, task lists, strikethrough, front matter, footnotes,
//! definition lists and math. A document without those is written as plain
//! CommonMark; each kind of extension used gives a warning. What has no Markdown
//! form keeps its content and gives a warning.

use rescribe_core::{ConversionResult, Document, EmitError, EmitOptions};
use rescribe_write_markdown::translate::{self, Dialect};

/// Emit a document as CommonMark.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as CommonMark with options, none of which change the output.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    Ok(translate::emit(doc, Dialect::CommonMark))
}
