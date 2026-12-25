//! GFM (GitHub Flavored Markdown) reader for rescribe.
//!
//! Reads CommonMark with GFM's tables, task lists and strikethrough, using
//! `commonmark-fmt`. URLs without angle brackets stay text, as `commonmark-fmt`
//! doesn't have GFM's extended autolinks.

pub mod translate;

use rescribe_core::{ConversionResult, Document, ParseError, ParseOptions};

/// Parse GFM input into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse GFM input into a document with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let extensions = translate::Extensions {
        tables: true,
        task_lists: true,
        strikethrough: true,
        front_matter: false,
        footnotes: false,
        definition_lists: false,
        math: false,
    };
    Ok(translate::parse(input, extensions))
}
