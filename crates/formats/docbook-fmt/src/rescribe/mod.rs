//! Translation between [`DocBookDoc`](crate::DocBookDoc) and rescribe's
//! `Document`.
//!
//! What DocBook can say and the IR has no kind or property for is kept under
//! `docbook:` properties, which the writer puts back. What neither direction
//! can keep is reported as a fidelity warning.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_bytes};
#[cfg(feature = "writer-builder")]
pub use write::emit;
