//! AST for EndNote XML bibliographies.
//!
//! EndNote's schema is closed only on paper: EndNote itself, Mendeley, Zotero
//! and others leave elements out, reorder them and add their own. So the tree is
//! generic, with every element, attribute and comment in source order, and
//! [`Record`] is a typed view of the `<record>` elements in it.
//!
//! Whitespace directly inside the elements that only group others (see
//! [`is_container`]) is layout and isn't kept. Everywhere else it is content.

use crate::node::clear_spans;

pub use crate::node::{AttrValue, Element, Leaf, LeafKind, OwnedAttrs, XmlNode};
pub use crate::structure::is_container;
pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The XML declaration, `<?xml version="1.0" encoding="UTF-8"?>`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct XmlDecl {
    pub version: String,
    /// The label of a Unicode encoding, or of another one in the WHATWG Encoding
    /// Standard that extends ASCII. The document is written in it. For any other
    /// label, the declaration and the document are written as UTF-8.
    pub encoding: Option<String>,
    pub standalone: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct EndNoteDoc {
    pub xml_decl: Option<XmlDecl>,
    /// The top level: normally one `<xml>` element, holding `<records>`.
    pub nodes: Vec<XmlNode>,
    pub span: Span,
}

impl EndNoteDoc {
    /// A UTF-8 document with these `<record>` elements.
    pub fn new(records: impl IntoIterator<Item = Element>) -> Self {
        let mut list = Element::new("records");
        list.children.extend(records.into_iter().map(XmlNode::from));
        EndNoteDoc {
            xml_decl: Some(XmlDecl {
                version: "1.0".to_string(),
                encoding: Some("UTF-8".to_string()),
                ..XmlDecl::default()
            }),
            nodes: vec![Element::new("xml").with_child(list).into()],
            span: Span::NONE,
        }
    }

    /// All records, whatever they are wrapped in. Word, for one, stores citations
    /// as `<EndNote><Cite><record>`.
    pub fn records(&self) -> impl Iterator<Item = Record<'_>> {
        let mut stack = vec![self.nodes.iter()];
        std::iter::from_fn(move || {
            loop {
                match stack.last_mut()?.next() {
                    None => {
                        stack.pop();
                    }
                    Some(XmlNode::Element(e)) if e.name == "record" => return Some(Record(e)),
                    Some(XmlNode::Element(e)) => {
                        stack.push(e.children.iter());
                    }
                    Some(XmlNode::Leaf(_)) => {}
                }
            }
        })
    }

    pub fn strip_spans(&self) -> EndNoteDoc {
        let mut doc = self.clone();
        doc.span = Span::NONE;
        if let Some(decl) = &mut doc.xml_decl {
            decl.span = Span::NONE;
        }
        clear_spans(&mut doc.nodes);
        doc
    }
}

/// A view of a `<record>` element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record<'a>(pub &'a Element);

/// The groups of contributors in `<contributors>`. What each means depends on
/// the reference type: a book's editors are its tertiary authors, those of a
/// journal article its secondary ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorRole {
    Authors,
    SecondaryAuthors,
    TertiaryAuthors,
    SubsidiaryAuthors,
    TranslatedAuthors,
}

impl<'a> Record<'a> {
    /// The elements at a path of element names below the record, such as
    /// `titles/secondary-title`.
    pub fn fields(&self, path: &str) -> Vec<&'a Element> {
        let mut found = vec![self.0];
        for name in path.split('/') {
            found = found
                .iter()
                .flat_map(|parent| parent.elements().filter(move |child| child.name == name))
                .collect();
        }
        found
    }

    /// The text of the first element at a path.
    pub fn text(&self, path: &str) -> Option<String> {
        self.fields(path).first().map(|field| field.text())
    }

    /// The reference type's number, the content of `<ref-type>`.
    pub fn ref_type(&self) -> Option<String> {
        self.text("ref-type")
    }

    pub fn ref_type_name(&self) -> Option<&'a str> {
        self.fields("ref-type").first()?.attr("name")
    }

    pub fn authors(&self, role: AuthorRole) -> Vec<&'a Element> {
        self.fields(match role {
            AuthorRole::Authors => "contributors/authors/author",
            AuthorRole::SecondaryAuthors => "contributors/secondary-authors/author",
            AuthorRole::TertiaryAuthors => "contributors/tertiary-authors/author",
            AuthorRole::SubsidiaryAuthors => "contributors/subsidiary-authors/author",
            AuthorRole::TranslatedAuthors => "contributors/translated-authors/author",
        })
    }

    pub fn title(&self) -> Option<String> {
        self.text("titles/title")
    }

    /// The journal, book or series the reference is part of.
    pub fn secondary_title(&self) -> Option<String> {
        self.text("titles/secondary-title")
    }

    pub fn year(&self) -> Option<String> {
        self.text("dates/year")
    }

    pub fn keywords(&self) -> Vec<&'a Element> {
        self.fields("keywords/keyword")
    }

    pub fn doi(&self) -> Option<String> {
        self.text("electronic-resource-num")
    }
}
