//! Translation between JATS documents and rescribe's [`Document`](rescribe_core::Document).
//!
//! What has no equivalent in the document model stays with its node: elements become `span` or
//! `div` nodes that carry their name as `jats:tag`, attributes become `jats:attr:*`, and comments,
//! processing instructions and unresolved references become raw nodes. Front matter becomes
//! metadata, see [`parse`].

mod attributes;
mod bibliography;
mod elements;
mod header;
mod read;
#[cfg(test)]
mod tests;
mod write;

pub use read::{parse, parse_bytes};
pub use write::emit;
