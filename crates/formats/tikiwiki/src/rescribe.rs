//! Translation between the TikiWiki AST and `rescribe::Document`.
//!
//! What has no standard node or property is kept in `tikiwiki:` properties,
//! or as `raw_inline` with format `tikiwiki`.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

const RAW_FORMAT: &str = "tikiwiki";

/// Property names.
mod key {
    pub const ANCHOR: &str = "tikiwiki:anchor";
    pub const BOX: &str = "tikiwiki:box";
    pub const CHAR_REF: &str = "tikiwiki:char-ref";
    pub const CONTAINER: &str = "tikiwiki:container";
    pub const FOLD: &str = "tikiwiki:fold";
    pub const IMPLICIT: &str = "tikiwiki:implicit";
    pub const NOWIKI: &str = "tikiwiki:nowiki";
    pub const NUMBERING: &str = "tikiwiki:numbering";
    pub const PARAMS: &str = "tikiwiki:params";
    pub const PREFORMATTED: &str = "tikiwiki:preformatted";
    pub const RELATION: &str = "tikiwiki:relation";
    pub const ROW_DELIMITER: &str = "tikiwiki:row-delimiter";
    pub const TITLE_BAR: &str = "tikiwiki:title-bar";
    pub const UNLABELED: &str = "tikiwiki:unlabeled";
    pub const WIDTH: &str = "tikiwiki:width";
    pub const WIKILINK: &str = "tikiwiki:wikilink";
}
