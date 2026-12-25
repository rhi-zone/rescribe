//! Translation between [`MuseDoc`](crate::MuseDoc) and rescribe's `Document`.
//!
//! Muse details without a cross-format meaning are kept in `muse:` properties,
//! so that a document read from Muse is written back the same.

#![cfg_attr(
    not(all(feature = "reader-ast", feature = "writer-builder")),
    allow(dead_code)
)]

use crate::ListKind;

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

/// `indent`, `marker`, `braces`, `line` or `tag`, where it isn't the default.
const SYNTAX: &str = "muse:syntax";
/// On a blockquote: `verse`.
const BLOCK_TYPE: &str = "muse:block-type";
/// On a heading whose `id` is an anchor on the line below: `below`.
const ANCHOR: &str = "muse:anchor";
/// On a raw block or inline: `comment`, `grid-table` or `evaluated`.
const RAW: &str = "muse:raw";
/// On a table row: `footer`.
const ROW: &str = "muse:row";
/// On a table row, or the table for rules at its end: how many rules precede.
const RULES: &str = "muse:rules";
/// On a table row: the alignment row above it, as `left,right,center,none,30`.
const ALIGNMENT: &str = "muse:alignment";
/// On a list: extra columns of indentation, where that isn't `nested_indent`.
const INDENT: &str = "muse:indent";
const EXACT: &str = "muse:exact";
const OPTIONS: &str = "muse:image-options";
const DIR: &str = "html:dir";
const LANG: &str = "html:lang";
const RUBY: &str = "muse:ruby";
const MATH: &str = "math_inline";
const MATH_SOURCE: &str = "math:source";
const CITE_TYPE: &str = "muse:cite-type";
const SECONDARY: &str = "muse:secondary";
/// On a span: `sans-serif` or `nbsp`.
const SPAN: &str = "muse:span";

/// The extra indentation to give a list in an item of `parent`. Under a number,
/// one more column lines it up with the text.
fn nested_indent(parent: ListKind) -> usize {
    usize::from(parent != ListKind::Bullet)
}
