//! AST<->rescribe::Document translation for the RIS format.
//!
//! Thin adapter layer that translates between `crate::ast` types and
//! rescribe's `Document` IR. This module only exists when the `rescribe`
//! feature is enabled; the rest of the crate has no rescribe dependency.

#[cfg(any(feature = "reader-ast", feature = "writer-builder"))]
mod date;
#[cfg(feature = "writer-builder")]
mod field;
#[cfg(feature = "writer-builder")]
mod name;
#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
