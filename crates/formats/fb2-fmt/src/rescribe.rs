//! Translation between [`FictionBook`](crate::FictionBook) and rescribe's `Document`.
//!
//! Every FB2 element becomes the node kind that means the same. Where the kind alone doesn't say
//! which element it was, `fb2:type` names it, and attributes without a property of their own are
//! kept as `fb2:attr:<name>`, so that [`emit`] can restore the original.
//!
//! The metadata has `title`, `author`, `genre`, `lang`, `keywords`, `date`, `publisher` and
//! `meta:annotation`. The rest of the description is there under `fb2:<section>:<element>`, such as
//! `fb2:publish-info:isbn`, for reading only: [`emit`] writes the description from `fb2:head`, its
//! XML, updated with the properties of the first kind.
//!
//! Heading levels, which FB2 doesn't have, are pandoc's: the title of a body is level 1, that of
//! a section one more than its parent's, and subtitles have the level of their section.

mod read;
mod write;

#[cfg(test)]
mod tests;

pub use read::{parse, parse_bytes, parse_with_options};
pub use write::{emit, emit_with_options};

const TYPE: &str = "fb2:type";
const ATTRIBUTE: &str = "fb2:attr:";
const LINK_TYPE: &str = "fb2:link-type";
/// The root element without its bodies and usable binaries. Marks a document read from FB2.
const HEAD: &str = "fb2:head";
/// Nodes before and after the root element.
const PROLOG: &str = "fb2:prolog";
const EPILOG: &str = "fb2:epilog";
/// The `<title>` of a note, usually its number.
const NOTE_TITLE: &str = "fb2:title";
/// Marks a node that was found where only bodies belong.
const OUTSIDE: &str = "fb2:outside-body";
/// Prefix of the metadata that is for reading only.
const VIEW: &str = "fb2:";
