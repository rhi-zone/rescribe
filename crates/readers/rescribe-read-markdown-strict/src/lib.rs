//! Markdown strict reader for rescribe.
//!
//! Reads CommonMark without extensions, using `commonmark-fmt`. That includes
//! fenced code blocks, which the original Markdown.pl didn't have.
//!
//! # Example
//!
//! ```
//! use rescribe_read_markdown_strict::parse;
//!
//! let md = "# Hello\n\nThis is **bold** text.";
//! let result = parse(md).unwrap();
//! ```

use rescribe_core::{ConversionResult, Document, ParseError, ParseOptions};
use rescribe_read_gfm::translate;

/// Parse strict Markdown into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse strict Markdown with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let extensions = translate::Extensions {
        tables: false,
        task_lists: false,
        strikethrough: false,
        front_matter: false,
        footnotes: false,
        definition_lists: false,
        math: false,
    };
    Ok(translate::parse(input, extensions))
}
