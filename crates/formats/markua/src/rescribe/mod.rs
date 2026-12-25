//! Translation between [`MarkuaDoc`](crate::MarkuaDoc) and rescribe's
//! `Document`.
//!
//! What Markua has and rescribe's standard nodes lack is kept as follows:
//!
//! - `markua:attributes` holds the attribute lists above a block or after an
//!   inline, in Markua notation and one per line. `id` and `classes` are also
//!   set as standard properties.
//! - `raw_block` nodes with the format `markua` hold document settings,
//!   directives, detached attribute lists, link definitions and malformed lines
//!   in braces.
//! - `markua:quiz_item` and `markua:quiz_answer` are the lines of a quiz.
//!   Hints and written answers have blocks as children.
//! - `math_block` is a code block in `$` or `@`.
//! - `div` has the kind of an aside or blurb in its `class`.
//! - Links from references have `markua:label` and `markua:reference`.
//! - `span` nodes with `markua:emoji` or `markua:blank` hold those as text.

mod read;
mod write;

use crate::ast::Block;
use crate::settings::{SettingValue, settings_entries};

pub use read::{parse, parse_with_options};
pub use write::{emit, emit_with_options};

/// The settings of a document, from its settings blocks and the detached
/// attribute lists between them. If a key occurs twice, the last one counts.
fn document_settings(blocks: &[Block]) -> Vec<(String, SettingValue)> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Settings { content, .. } => out.append(&mut settings_entries(content)),
            Block::AttributeList {
                attributes,
                attached: false,
                ..
            } => {
                // Within a list, the first one counts.
                for attribute in attributes.iter().rev() {
                    let value = SettingValue::Text(attribute.value.clone());
                    out.push((attribute.key.clone(), value));
                }
            }
            _ => break,
        }
    }
    out
}

/// Properties the module defines.
mod key {
    pub const ATTRIBUTES: &str = "markua:attributes";
    /// Attributes in the opening line of a `{name}` block.
    pub const OPENER: &str = "markua:opener-attributes";
    /// `true` for `{name}` … `{/name}`, as opposed to `A> `.
    pub const BRACES: &str = "markua:braces";
    pub const CLASS: &str = "class";
    pub const LABEL: &str = "markua:label";
    /// `full`, `collapsed` or `shortcut`.
    pub const REFERENCE: &str = "markua:reference";
    pub const AUTOLINK: &str = "markua:autolink";
    pub const ENDNOTE: &str = "markua:endnote";
    pub const EMOJI: &str = "markua:emoji";
    pub const BLANK: &str = "markua:blank";
    /// The attributes follow a word, not a bracketed span.
    pub const WORD: &str = "markua:word";
    /// The rest of a code block's info string.
    pub const META: &str = "markua:meta";
    pub const INDENTED: &str = "markua:indented";
    pub const KIND: &str = "markua:kind";
    pub const NUMBER: &str = "markua:number";
    pub const MATH: &str = "math:source";
    pub const MATH_FLAVOR: &str = "math:flavor";
    /// How a math block names its format, unless it is `$` or `@`. Empty if
    /// only its attributes do.
    pub const MATH_NAME: &str = "markua:math-name";

    pub const QUIZ_ITEM: &str = "markua:quiz_item";
    pub const QUIZ_ANSWER: &str = "markua:quiz_answer";
    pub const FORMAT: &str = "markua";
}

#[cfg(test)]
mod tests;
