//! Translation between [`TextileDoc`](crate::TextileDoc) and rescribe's
//! `Document`.
//!
//! What only Textile has is kept in `textile:` properties and node kinds.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

/// The text that `"$":url` shows: the URL without its scheme, or all of it when
/// it comes from an alias.
fn shown_url(url: &str, alias: bool) -> &str {
    let known = [
        "http", "https", "ftp", "mailto", "file", "tel", "callto", "sftp",
    ];
    match url.split_once(':') {
        Some((scheme, rest)) if !alias && known.contains(&scheme) => rest.trim_start_matches('/'),
        _ => url,
    }
}

/// `textile:` properties, on the node of the construct they belong to.
mod props {
    /// Bool. The phrase is a citation (`??`).
    pub const CITE: &str = "textile:cite";
    /// String, `**` or `__`: the delimiter, where it isn't the usual one.
    pub const DELIMITER: &str = "textile:delimiter";
    /// Bool. Written in square brackets.
    pub const BRACKETED: &str = "textile:bracketed";
    /// Bool. The span is an acronym, whose meaning is in `title`.
    pub const ABBR: &str = "textile:abbr";
    /// String. Name of the link alias that `url` was taken from.
    pub const ALIAS: &str = "textile:alias";
    /// Bool. The link's text is written as `$`, which shows its URL.
    pub const SELF_LINK: &str = "textile:self-link";
    /// Bool. The link is written as part of the image it holds (`!a.png!:url`).
    pub const IMAGE_LINK: &str = "textile:image-link";
    /// Bool. The paragraph is rendered without a `<p>`. When it holds tags of
    /// block elements, it is a `div`.
    pub const BARE: &str = "textile:bare";
    /// Bool. A reference that isn't a link (`[1!]`).
    pub const UNLINKED: &str = "textile:unlinked";
    /// String. Which links back to show, on `note#` and `notelist`.
    pub const BACKLINKS: &str = "textile:backlinks";
    /// Bool. On `notelist`: include unreferenced notes.
    pub const UNREFERENCED: &str = "textile:unreferenced";
    /// Bool. The list continues the numbering of the one before (`#_`).
    pub const CONTINUED: &str = "textile:continued";
    /// String. The number written on an item other than the first.
    pub const NUMBER: &str = "textile:number";
    /// Bool. `pre.` rather than `bc.`.
    pub const PREFORMATTED: &str = "textile:preformatted";
    /// Bool. `bq..` rather than `bq.`.
    pub const EXTENDED: &str = "textile:extended";
    /// String. The source of a quotation or phrase.
    pub const CITE_URL: &str = "textile:cite-url";
    pub const SUMMARY: &str = "textile:summary";
    /// String. A table's column specification.
    pub const COLUMNS: &str = "textile:columns";
    /// Bool. The definition list is written as `- term := description`.
    pub const REDCLOTH: &str = "textile:redcloth";
    pub const VALIGN: &str = "textile:valign";
    pub const INDENT_LEFT: &str = "textile:indent-left";
    pub const INDENT_RIGHT: &str = "textile:indent-right";
    /// Node kinds.
    pub const COMMENT_NODE: &str = "textile:comment";
    pub const NOTE_LIST_NODE: &str = "textile:notelist";
    pub const LINK_ALIAS_NODE: &str = "textile:link-alias";
}
