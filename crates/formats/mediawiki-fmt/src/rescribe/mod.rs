//! AST↔`rescribe::Document` translation.
//!
//! Details of the source that the IR has no kind or property for are kept in
//! `mediawiki:` and `html:` properties, which the write direction reads back:
//!
//! - `mediawiki:raw`: the markup of a node the IR can only approximate
//! - `mediawiki:target`: a link target as written
//! - `mediawiki:attrs`, `html:attrs`: raw attribute text
//! - `html:tag`: the HTML tag a node was written with

#[cfg(all(feature = "reader-ast", feature = "writer-builder"))]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(all(feature = "reader-ast", feature = "writer-builder"))]
pub use read::parse;
#[cfg(feature = "writer-builder")]
pub use write::emit;
