//! Translation between [`EndNoteDoc`](crate::EndNoteDoc) and rescribe's
//! `Document`.
//!
//! A record becomes a `bibliography_entry` with a `bibliography_field` per
//! field, in source order. `endnote:field` holds the field's element path in
//! the record (without `contributors/`; `.` is the record itself), and `<style>`
//! runs become inline nodes. The reference type, record number, label and year
//! are properties of the entry. What an element means can depend on the
//! reference type; Zotero's EndNote translator decides, as the only published
//! description.
//!
//! White space around and within values is layout, except for the line breaks in
//! abstracts and notes, which EndNote writes as `&#xD;`.
//!
//! The entry also has the record's XML in `endnote:raw`. The writer uses that as
//! long as it still says the same as the entry; otherwise, and for entries from
//! other formats, it builds a new record.
//!
//! The XML declaration isn't carried over: output is always UTF-8.

mod foreign;
mod read;
mod text;
mod types;
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_bytes, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

const FORMAT: &str = "endnotexml";
const FIELD: &str = "endnote:field";
/// The path of text that is directly in the record.
const RECORD_PATH: &str = ".";
const RAW: &str = "endnote:raw";
const REF_TYPE: &str = "endnote:type";
const REF_TYPE_NAME: &str = "endnote:ref-type-name";
const REC_NUMBER: &str = "endnote:rec-number";
const LABEL: &str = "endnote:label";
/// The label, else the record number, else made up from author and year.
const KEY: &str = "endnote:key";
/// Attributes of `<key>` and the properties that hold them.
const KEY_ATTRS: [(&str, &str); 2] = [("app", "endnote:app"), ("db-id", "endnote:db-id")];
