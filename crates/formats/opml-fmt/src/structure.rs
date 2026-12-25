//! Which elements mean what where. Shared by all readers.

use crate::ast::{Diagnostic, Severity, Span};
use crate::xml::{Attrs, Nesting, report};

/// The fields of `<head>` that the specification defines.
const HEAD_FIELDS: [&[u8]; 13] = [
    b"title",
    b"dateCreated",
    b"dateModified",
    b"ownerName",
    b"ownerEmail",
    b"ownerId",
    b"docs",
    b"expansionState",
    b"vertScrollState",
    b"windowTop",
    b"windowLeft",
    b"windowBottom",
    b"windowRight",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Opml,
    Head,
    Body,
    Outline,
    /// An element without a type of its own.
    Other,
}

#[derive(Debug, Default)]
pub(crate) struct Structure {
    pub(crate) nesting: Nesting<Kind>,
    /// Inside a fragment even the top level is content.
    fragment: bool,
    seen_opml: bool,
    seen_head: bool,
    seen_body: bool,
    seen_fields: [bool; HEAD_FIELDS.len()],
}

impl Structure {
    #[cfg(feature = "rescribe")]
    pub(crate) fn fragment() -> Self {
        Structure {
            fragment: true,
            ..Structure::default()
        }
    }

    /// Whether whitespace in the current element is layout.
    pub(crate) fn in_layout(&self) -> bool {
        match self.nesting.top() {
            None => !self.fragment,
            Some(kind) => *kind != Kind::Other,
        }
    }

    /// Reports what the specification requires of the element. Nothing is lost
    /// where it only does so with [`Severity::Info`].
    pub(crate) fn open(
        &mut self,
        name: &[u8],
        attrs: &Attrs<'_>,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Kind {
        let lacks = |name| !attrs.iter().any(|(key, _)| key == name);
        let kind = match (self.nesting.top(), name) {
            (None, b"opml") if !self.seen_opml && !self.fragment => {
                self.seen_opml = true;
                Kind::Opml
            }
            (Some(Kind::Opml), b"head") if !self.seen_head => {
                self.seen_head = true;
                Kind::Head
            }
            (Some(Kind::Opml), b"body") if !self.seen_body => {
                self.seen_body = true;
                Kind::Body
            }
            (Some(Kind::Body | Kind::Outline), b"outline") => Kind::Outline,
            _ => Kind::Other,
        };
        match kind {
            Kind::Opml if lacks("version") => {
                let message = "<opml> has no version";
                report(diagnostics, Severity::Warning, span, message);
            }
            Kind::Outline if lacks("text") => {
                let message = "<outline> has no text";
                report(diagnostics, Severity::Info, span, message);
            }
            Kind::Other if self.nesting.top() == Some(&Kind::Head) => {
                if let Some(i) = HEAD_FIELDS.iter().position(|&field| field == name)
                    && std::mem::replace(&mut self.seen_fields[i], true)
                {
                    let message = "repeated field in <head>";
                    report(diagnostics, Severity::Warning, span, message);
                }
            }
            _ => {}
        }
        self.nesting.push(name, kind);
        kind
    }

    /// Report what can only be known at the end of the input.
    pub(crate) fn check_complete(&self, end: usize, diagnostics: &mut Vec<Diagnostic>) {
        let end = Span::new(end, end);
        if self.fragment {
            return;
        }
        if !self.seen_opml {
            report(diagnostics, Severity::Warning, end, "no <opml> element");
        } else {
            if !self.seen_head {
                report(diagnostics, Severity::Info, end, "<opml> has no <head>");
            }
            if !self.seen_body {
                report(diagnostics, Severity::Warning, end, "<opml> has no <body>");
            }
        }
    }
}

impl Kind {
    /// The element's name, which [`Kind::Other`] doesn't determine.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Opml => "opml",
            Kind::Head => "head",
            Kind::Body => "body",
            Kind::Outline => "outline",
            Kind::Other => "",
        }
    }
}
