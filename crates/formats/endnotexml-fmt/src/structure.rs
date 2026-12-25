//! Which elements only group other elements. Shared by all readers and writers.

use crate::ast::{Diagnostic, Severity, Span};
use crate::xml::{Nesting, report};

/// Whether an element of this name only groups others. That holds where all
/// elements around it do too, and for `<record>` anywhere.
pub fn is_container(name: &str) -> bool {
    matches!(
        name,
        "xml"
            | "EndNote"
            | "Cite"
            | "records"
            | "record"
            | "foreign-keys"
            | "contributors"
            | "authors"
            | "secondary-authors"
            | "tertiary-authors"
            | "subsidiary-authors"
            | "translated-authors"
            | "titles"
            | "periodical"
            | "alt-periodical"
            | "keywords"
            | "dates"
            | "pub-dates"
            | "copyright-dates"
            | "urls"
            | "web-urls"
            | "pdf-urls"
            | "text-urls"
            | "related-urls"
            | "image-urls"
    )
}

pub(crate) fn is_layout(name: &str, parent_is_layout: bool) -> bool {
    is_container(name) && (parent_is_layout || name == "record")
}

/// The open elements, each with whether it is a container.
#[derive(Debug, Default)]
pub(crate) struct Structure {
    pub(crate) nesting: Nesting<bool>,
    seen_root: bool,
}

impl Structure {
    /// Whether whitespace in the current element is layout.
    pub(crate) fn in_layout(&self) -> bool {
        self.nesting.top().copied().unwrap_or(true)
    }

    pub(crate) fn open(&mut self, raw_name: &[u8], name: &str) {
        self.seen_root |= matches!(name, "xml" | "EndNote");
        let layout = is_layout(name, self.in_layout());
        self.nesting.push(raw_name, layout);
    }

    /// Report what can only be known at the end of the input.
    pub(crate) fn check_complete(&self, end: usize, diagnostics: &mut Vec<Diagnostic>) {
        if !self.seen_root {
            let end = Span::new(end, end);
            report(diagnostics, Severity::Warning, end, "no <xml> element");
        }
    }
}
