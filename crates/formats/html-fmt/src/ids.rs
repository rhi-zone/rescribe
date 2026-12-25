//! Stable node identifiers.
use std::fmt;

/// Stable identity of a node in an event stream. Never reused.
///
/// `NodeId(0)` is reserved for the (never emitted) document root — the
/// implicit parent of top-level nodes such as the doctype and the `<html>`
/// element.
#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub(crate) u64);

impl NodeId {
    /// The implicit document root. Never appears in an `Event` as the
    /// subject of a `StartElement`/`Text`/etc. — only ever as a `parent`.
    pub const DOCUMENT: NodeId = NodeId(0);

    /// Construct an arbitrary `NodeId` for tests and doctests external to
    /// this crate, which build event streams by hand.
    pub fn for_doctest(n: u64) -> NodeId {
        NodeId(n)
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.0)
    }
}
