//! Translation between [`AnsiDoc`](crate::AnsiDoc) and rescribe's `Document`.
//!
//! Reading groups the flat stream into paragraphs, separated by blank lines.
//! Styled text becomes `strong`, `emphasis` and so on, with attributes that
//! have no node kind on a `span`. A control function becomes a `raw_inline`
//! inside a paragraph and a `raw_block` between them, either with its `content`
//! verbatim or, if [`AnsiNode`](crate::AnsiNode) models it, with an `ansi:type`
//! property and its parameters.
//!
//! The background color is kept on control functions that erase, because
//! terminals fill what they erase with it.
//!
//! Links are written as OSC 8 hyperlinks. A terminal without support for them
//! shows only the link's text, and the URL is nowhere to be seen; there is no
//! way to detect that. URLs are percent-encoded, as OSC 8 allows only printable
//! ASCII.
//!
//! Control characters in a document's text, including C1 controls, are replaced
//! so that they can't act as escape sequences. Raw `ansi` nodes are written
//! verbatim.
//!
//! Writing renders structure ANSI doesn't have as text: `#` before headings,
//! bullets and numbers before list items, box-drawing bars around quotes and
//! table cells. Reading that back gives text, so each comes with a warning.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
/// Color names in palette order, as used in `ansi-red` and `ansi-bright-red`.
const COLOR_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];
