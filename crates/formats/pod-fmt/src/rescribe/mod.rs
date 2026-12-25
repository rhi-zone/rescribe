//! Conversion between [`crate::PodDoc`] and rescribe's `Document`.
//!
//! What only POD distinguishes is kept in `pod:` properties, which the writer
//! turns back into the original construct:
//!
//! | Property | On | Meaning |
//! |---|---|---|
//! | `pod:over` | list, definition list, block quote | the text after `=over` |
//! | `pod:marker` | list item | a marker other than `*` or the item's `N.` |
//! | `pod:inline` | list item | text follows the marker on the `=item` line |
//! | `pod:indent` | code block | indentation removed from each line |
//! | `pod:parameter` | raw block, region | the rest of the `=begin` line |
//! | `pod:region` | div | the format of a `:format` region |
//! | `pod:for` | div, raw block | written as `=for` |
//! | `pod:nonpod` | raw block | text outside POD blocks |
//! | `pod:format` | emphasis, span, raw inline | `filename`, `nonbreaking`, `index` |
//! | `pod:target` | link | the link target's source |
//!
//! Headings and definition terms get an `id`: their text in lower case, with
//! spaces as hyphens, keeping only letters, digits, `-`, `_` and `.`. If nothing
//! is left it is `section`. If it is taken, `-1`, `-2` and so on are added;
//! headings get their ids before terms. A link to a section of the same page has
//! the URL `#id` of the first heading, or else term, with that text. If there is
//! none, the id is what the text would normally get.
//!
//! Conversion recurses, as do operations on `Document` itself, so nesting depth
//! is limited by the stack.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_bytes, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

/// The id of the first heading, or else definition term, with each text.
#[cfg(feature = "reader-ast")]
#[derive(Default)]
struct Sections(std::collections::HashMap<String, String>);

#[cfg(feature = "reader-ast")]
impl Sections {
    /// Headings have to be added before terms.
    fn add(&mut self, text: &str, id: &str) {
        self.0
            .entry(section_name(text))
            .or_insert_with(|| id.to_string());
    }

    fn url(&self, target: &crate::LinkTarget) -> String {
        match (&target.name, &target.section) {
            (None, Some(section)) => match self.0.get(&section_name(section)) {
                Some(id) => format!("#{id}"),
                None => format!("#{}", anchor(section)),
            },
            (Some(name), Some(section)) => format!("{name}/{section}"),
            (Some(name), None) => name.clone(),
            (None, None) => String::new(),
        }
    }
}

/// The text by which links name a section. A heading's own text can have extra
/// spaces, around an index entry for one.
#[cfg(feature = "reader-ast")]
fn section_name(text: &str) -> String {
    let words = text.split([' ', '\t', '\n', '\r']);
    words
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(feature = "reader-ast")]
fn anchor(text: &str) -> String {
    let id: String = text
        .trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') => Some(c),
            _ => None,
        })
        .flat_map(char::to_lowercase)
        .collect();
    if id.is_empty() { "section".into() } else { id }
}
