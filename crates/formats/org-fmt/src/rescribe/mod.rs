//! AST<->rescribe::Document translation for Org-mode.
//!
//! Thin adapter layer that translates between [`crate::OrgDoc`] and
//! rescribe's `Document` IR. This module only exists when the `rescribe`
//! feature is enabled. Both directions need `reader-ast` and `writer-builder`:
//! constructs without an equivalent on the other side are kept as Org source,
//! which the reader has the crate write and the writer has it parse.

#[cfg(feature = "writer-builder")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "writer-builder")]
pub mod builder;

#[cfg(feature = "writer-builder")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};
