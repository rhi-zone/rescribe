//! Resolving `&name;` references to replacement text, combining a
//! document's own DTD-declared entities with the standard table.

use crate::decl::{DtdEntities, EntityDeclKind};
use crate::reference::{Piece, Pieces, predefined};
use crate::standard::resolve_standard;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

/// Where an entity's replacement text came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Resolved via an entity declared in the document's own DTD internal
    /// subset (or a parameter entity expanded into it).
    Document,
    /// One of XML's five predefined entities, or resolved via the standard
    /// WHATWG HTML5 / ISO 8879 & 9573-derived table.
    Standard,
}

/// The outcome of resolving one entity name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution<'a> {
    /// Replacement text was found.
    Resolved { text: Cow<'a, str>, source: Source },
    /// The entity is declared, but as an external entity (`SYSTEM`/`PUBLIC`)
    /// — its replacement text lives in a file this crate does not fetch.
    /// The identifiers are included so a caller who *does* want to fetch it
    /// can.
    ExternalUnresolved {
        public_id: Option<&'a str>,
        system_id: &'a str,
    },
    /// Not found in the document's declared entities or the standard table,
    /// or, from [`EntityResolver::resolve`], declared but not expandable (see
    /// [`ResolveError`]).
    /// Per rescribe's (and generally, any lossless converter's) rules, this
    /// is not an error — callers should raw-preserve the original
    /// `&name;` text rather than dropping it.
    Unknown,
}

impl Resolution<'_> {
    /// The resolved text, if any (`None` for [`Resolution::ExternalUnresolved`]
    /// and [`Resolution::Unknown`]).
    pub fn text(&self) -> Option<&str> {
        match self {
            Resolution::Resolved { text, .. } => Some(text),
            _ => None,
        }
    }
}

const MAX_RESOLUTION_DEPTH: usize = 64;
const EXPANSION_ALLOWANCE: usize = 1 << 20;

/// Why a declared internal entity has no replacement text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResolveError {
    /// The entity refers to itself, directly or through others, or to an
    /// entity that does.
    Recursive,
    /// The entity refers to others that refer to others, and so on, more
    /// than 64 levels deep.
    TooDeep,
    /// The entities it refers to add up to more than 1 MiB plus the length
    /// of all the document's entity declarations.
    TooLarge,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ResolveError::Recursive => "entity refers to itself",
            ResolveError::TooDeep => "entity references are nested too deeply",
            ResolveError::TooLarge => "entity expands to too much text",
        })
    }
}

impl std::error::Error for ResolveError {}

/// A reusable entity resolver: build once from a document's DTD-declared
/// entities (or [`DtdEntities::empty`] if it has none), then query it for
/// every `&name;` reference found while walking the document.
///
/// ```
/// use xml_entities::{DtdEntities, EntityResolver, Resolution, Source};
///
/// let (declared, _diagnostics) = DtdEntities::parse_doctype(
///     r#"root [ <!ENTITY custom "hand-rolled text"> ]"#,
/// );
/// let resolver = EntityResolver::new(declared);
///
/// // Resolved via the document's own declaration:
/// assert_eq!(
///     resolver.resolve("custom"),
///     Resolution::Resolved { text: "hand-rolled text".into(), source: Source::Document },
/// );
/// // Falls back to the standard table for entities the document didn't declare:
/// assert_eq!(
///     resolver.resolve("eacute"),
///     Resolution::Resolved { text: "\u{e9}".into(), source: Source::Standard },
/// );
/// // Unknown entities resolve to `Unknown` rather than an error, so a
/// // caller can raw-preserve the original `&name;` text losslessly.
/// assert_eq!(resolver.resolve("not-a-real-entity"), Resolution::Unknown);
/// ```
#[derive(Debug, Clone)]
pub struct EntityResolver {
    declared: DtdEntities,
    /// What expanding each declared internal entity takes. Known up front, so
    /// that refusing one costs nothing however often it is referenced.
    extents: HashMap<String, Extent>,
    /// The greatest [`Extent::nested`] that gets expanded.
    limit: usize,
}

/// The size of an entity's expansion.
#[derive(Debug, Clone, Copy, Default)]
struct Extent {
    /// Bytes of the replacement texts of all entities referenced from this
    /// one, at any depth, as often as they are. This bounds the work and,
    /// up to a small factor for the standard table's texts, the result.
    nested: usize,
    /// Levels of declared entities below this one.
    depth: usize,
    recursive: bool,
}

/// Work out the extents of all internal entities, in time linear in the
/// length of the declarations. Doesn't recurse, as nesting is up to the
/// document.
fn extents(declared: &DtdEntities) -> HashMap<String, Extent> {
    struct Open<'a> {
        name: &'a str,
        pieces: Pieces<'a>,
        extent: Extent,
    }
    // `None` for the entities on the stack.
    let mut known: HashMap<&str, Option<Extent>> = HashMap::new();
    let mut stack: Vec<Open<'_>> = Vec::new();
    for root in declared.iter() {
        let EntityDeclKind::Internal(value) = &root.kind else {
            continue;
        };
        if known.contains_key(root.name.as_str()) {
            continue;
        }
        known.insert(&root.name, None);
        stack.push(Open {
            name: &root.name,
            pieces: Pieces::new(value),
            extent: Extent::default(),
        });
        while let Some(open) = stack.last_mut() {
            let Some(piece) = open.pieces.next() else {
                known.insert(open.name, Some(open.extent));
                let (len, done) = (value_len(declared, open.name), open.extent);
                stack.pop();
                if let Some(parent) = stack.last_mut() {
                    parent.extent.include(len, done);
                }
                continue;
            };
            let Piece::Entity(name) = piece else { continue };
            let Some((name, value)) = internal(declared, name) else {
                continue;
            };
            match known.get(name) {
                Some(Some(extent)) => open.extent.include(value.len(), *extent),
                Some(None) => open.extent.recursive = true,
                None => {
                    known.insert(name, None);
                    stack.push(Open {
                        name,
                        pieces: Pieces::new(value),
                        extent: Extent::default(),
                    });
                }
            }
        }
    }
    known
        .into_iter()
        .filter_map(|(name, extent)| Some((name.to_string(), extent?)))
        .collect()
}

impl Extent {
    /// Add a reference to an entity with `len` bytes of replacement text.
    fn include(&mut self, len: usize, child: Extent) {
        self.nested = self.nested.saturating_add(len).saturating_add(child.nested);
        self.depth = self.depth.max(child.depth + 1);
        self.recursive |= child.recursive;
    }
}

/// The name and replacement text of `name`, if it is declared as an internal
/// entity and that declaration counts.
fn internal<'a>(declared: &'a DtdEntities, name: &str) -> Option<(&'a str, &'a str)> {
    if predefined(name).is_some() {
        return None;
    }
    let decl = declared.get(name)?;
    match &decl.kind {
        EntityDeclKind::Internal(value) => Some((&decl.name, value)),
        EntityDeclKind::External { .. } => None,
    }
}

fn value_len(declared: &DtdEntities, name: &str) -> usize {
    internal(declared, name).map_or(0, |(_, value)| value.len())
}

impl EntityResolver {
    /// Build a resolver from a document's declared entities. Pass
    /// [`DtdEntities::empty`] for documents with no DOCTYPE or no internal
    /// subset — the resolver then falls back to the standard table alone.
    pub fn new(declared: DtdEntities) -> Self {
        let declared_len: usize = declared
            .iter()
            .map(|decl| value_len(&declared, &decl.name))
            .sum();
        Self {
            extents: extents(&declared),
            limit: EXPANSION_ALLOWANCE + declared_len,
            declared,
        }
    }

    /// The document-declared entities this resolver was built from.
    pub fn declared(&self) -> &DtdEntities {
        &self.declared
    }

    /// Resolve one entity name (without the surrounding `&` and `;`).
    ///
    /// Document-declared entities take priority over the standard table,
    /// but not over XML's five predefined entities, which no declaration can
    /// give another meaning.
    ///
    /// References in the replacement text of an internal entity are resolved
    /// too, except those to external or unknown entities, which stay in the
    /// text as `&name;`.
    ///
    /// An entity that can't be expanded resolves to [`Resolution::Unknown`],
    /// never to a partial text. [`EntityResolver::try_resolve`] tells why.
    pub fn resolve<'a>(&'a self, name: &str) -> Resolution<'a> {
        self.try_resolve(name).unwrap_or(Resolution::Unknown)
    }

    /// Like [`EntityResolver::resolve`], but an entity that is declared in a
    /// way that can't be expanded, or only to an excessive size, is an error.
    pub fn try_resolve<'a>(&'a self, name: &str) -> Result<Resolution<'a>, ResolveError> {
        let standard = |text| Resolution::Resolved {
            text: Cow::Borrowed(text),
            source: Source::Standard,
        };
        if predefined(name).is_none()
            && let Some(decl) = self.declared.get(name)
        {
            return match &decl.kind {
                EntityDeclKind::Internal(value) => {
                    self.check(name)?;
                    let text = if value.contains('&') {
                        let mut out = String::with_capacity(value.len());
                        self.expand(value, &mut out);
                        Cow::Owned(out)
                    } else {
                        Cow::Borrowed(value.as_str())
                    };
                    Ok(Resolution::Resolved {
                        text,
                        source: Source::Document,
                    })
                }
                EntityDeclKind::External {
                    public_id,
                    system_id,
                    ..
                } => Ok(Resolution::ExternalUnresolved {
                    public_id: public_id.as_deref(),
                    system_id,
                }),
            };
        }
        Ok(resolve_standard(name).map_or(Resolution::Unknown, standard))
    }

    fn check(&self, name: &str) -> Result<(), ResolveError> {
        let extent = self.extents.get(name).copied().unwrap_or_default();
        if extent.recursive {
            Err(ResolveError::Recursive)
        } else if extent.depth > MAX_RESOLUTION_DEPTH {
            Err(ResolveError::TooDeep)
        } else if extent.nested > self.limit {
            Err(ResolveError::TooLarge)
        } else {
            Ok(())
        }
    }

    /// Append `value`, the replacement text of an entity that passed
    /// [`EntityResolver::check`], with its references resolved. What they
    /// stand for isn't searched for references again (section 4.4).
    fn expand(&self, value: &str, out: &mut String) {
        for piece in Pieces::new(value) {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Char(c) => out.push(c),
                Piece::StrayAmpersand => out.push('&'),
                Piece::Entity(name) => {
                    if let Some((_, value)) = internal(&self.declared, name) {
                        self.expand(value, out);
                    } else if let Some(text) = self.resolve(name).text() {
                        out.push_str(text);
                    } else {
                        out.push('&');
                        out.push_str(name);
                        out.push(';');
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decl::DtdEntities;

    #[test]
    fn falls_back_to_standard_table_when_undeclared() {
        let resolver = EntityResolver::new(DtdEntities::empty());
        assert_eq!(
            resolver.resolve("amp"),
            Resolution::Resolved {
                text: "&".into(),
                source: Source::Standard
            }
        );
    }

    #[test]
    fn document_declaration_overrides_standard_table() {
        // "amp" isn't a realistic override, so use a name that's real in
        // both places conceptually: document declares its own custom
        // meaning, which must win.
        let (declared, _) = DtdEntities::parse_subset(r#"<!ENTITY custom "mine">"#);
        let resolver = EntityResolver::new(declared);
        assert_eq!(
            resolver.resolve("custom"),
            Resolution::Resolved {
                text: "mine".into(),
                source: Source::Document
            }
        );
    }

    #[test]
    fn unknown_entity_is_unknown_not_error() {
        let resolver = EntityResolver::new(DtdEntities::empty());
        assert_eq!(resolver.resolve("totally-made-up"), Resolution::Unknown);
    }

    #[test]
    fn external_entity_is_reported_unresolved_with_identifiers() {
        let (declared, _) = DtdEntities::parse_subset(r#"<!ENTITY foo SYSTEM "foo.xml">"#);
        let resolver = EntityResolver::new(declared);
        assert_eq!(
            resolver.resolve("foo"),
            Resolution::ExternalUnresolved {
                public_id: None,
                system_id: "foo.xml"
            }
        );
    }

    #[test]
    fn resolves_nested_entity_references_recursively() {
        let (declared, _) =
            DtdEntities::parse_subset(r#"<!ENTITY inner "world"><!ENTITY outer "hello &inner;">"#);
        let resolver = EntityResolver::new(declared);
        assert_eq!(
            resolver.resolve("outer"),
            Resolution::Resolved {
                text: "hello world".into(),
                source: Source::Document
            }
        );
    }

    #[test]
    fn resolves_nested_reference_into_standard_table() {
        let (declared, _) = DtdEntities::parse_subset(r#"<!ENTITY greeting "caf&eacute;">"#);
        let resolver = EntityResolver::new(declared);
        assert_eq!(
            resolver.resolve("greeting"),
            Resolution::Resolved {
                text: "caf\u{e9}".into(),
                source: Source::Document
            }
        );
    }

    fn resolver(subset: &str) -> EntityResolver {
        EntityResolver::new(DtdEntities::parse_subset(subset).0)
    }

    fn text(resolver: &EntityResolver, name: &str) -> String {
        match resolver.try_resolve(name) {
            Ok(Resolution::Resolved { text, .. }) => text.into_owned(),
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn recursive_entities_are_an_error() {
        let resolver = resolver(
            r#"<!ENTITY loop "&loop;"><!ENTITY a "&b;"><!ENTITY b "x&a;&c;"><!ENTITY c "&b;">
            <!ENTITY outside "&c;"><!ENTITY fine "y">"#,
        );
        for name in ["loop", "a", "b", "c", "outside"] {
            assert_eq!(
                resolver.try_resolve(name),
                Err(ResolveError::Recursive),
                "{name}"
            );
            assert_eq!(resolver.resolve(name), Resolution::Unknown);
        }
        assert_eq!(text(&resolver, "fine"), "y");
    }

    #[test]
    fn repeated_nested_references_are_all_expanded() {
        let resolver = resolver(r#"<!ENTITY a "x"><!ENTITY b "&a;&a;"><!ENTITY c "&a;&b;&a;&b;">"#);
        assert_eq!(text(&resolver, "b"), "xx");
        assert_eq!(text(&resolver, "c"), "xxxxxx");
    }

    #[test]
    fn multiplying_entities_are_refused_at_once() {
        // With an empty innermost entity, the result is small but the work isn't.
        for innermost in ["lol", ""] {
            let mut subset = format!("<!ENTITY e0 '{innermost}'>");
            for i in 1..60 {
                subset.push_str(&format!(
                    "<!ENTITY e{i} '{}'>",
                    format!("&e{};", i - 1).repeat(10)
                ));
            }
            let resolver = resolver(&subset);
            assert_eq!(text(&resolver, "e3"), innermost.repeat(1000));
            for _ in 0..100_000 {
                assert_eq!(resolver.try_resolve("e59"), Err(ResolveError::TooLarge));
            }
            assert_eq!(resolver.resolve("e59"), Resolution::Unknown);
        }
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_stack_overflow() {
        let mut subset = String::from("<!ENTITY e0 'x'>");
        for i in 1..100_000 {
            subset.push_str(&format!("<!ENTITY e{i} '&e{};'>", i - 1));
        }
        let resolver = resolver(&subset);
        assert_eq!(text(&resolver, "e64"), "x");
        assert_eq!(resolver.try_resolve("e65"), Err(ResolveError::TooDeep));
        assert_eq!(resolver.try_resolve("e99999"), Err(ResolveError::TooDeep));
    }

    #[test]
    fn a_large_entity_can_be_used_by_another() {
        let large = "x".repeat(3 << 20);
        let resolver = resolver(&format!("<!ENTITY a '{large}'><!ENTITY b '&a;'>"));
        assert_eq!(text(&resolver, "b").len(), large.len());
    }

    #[test]
    fn predefined_entities_keep_their_meaning() {
        let resolver = resolver(
            r#"<!ENTITY lt "&#38;#60;"><!ENTITY amp "&#38;#38;"><!ENTITY gt "wrong">
            <!ENTITY e "&lt;&amp;&gt;">"#,
        );
        for (name, c) in [("lt", "<"), ("amp", "&"), ("gt", ">")] {
            assert_eq!(
                resolver.resolve(name),
                Resolution::Resolved {
                    text: c.into(),
                    source: Source::Standard
                }
            );
        }
        assert_eq!(text(&resolver, "e"), "<&>");
    }

    #[test]
    fn escaped_references_are_resolved_exactly_once() {
        // From appendix D.
        let resolver = resolver(
            r#"<!ENTITY example "An ampersand (&#38;#38;) may be escaped
numerically (&#38;#38;#38;) or with a general entity (&amp;amp;).">"#,
        );
        assert_eq!(
            text(&resolver, "example"),
            "An ampersand (&) may be escaped\nnumerically (&#38;) or with a general entity (&amp;)."
        );
    }

    #[test]
    fn nested_unresolvable_reference_left_verbatim() {
        let (declared, _) = DtdEntities::parse_subset(r#"<!ENTITY a "x &nosuchentity; y">"#);
        let resolver = EntityResolver::new(declared);
        assert_eq!(
            resolver.resolve("a"),
            Resolution::Resolved {
                text: "x &nosuchentity; y".into(),
                source: Source::Document
            }
        );
    }
}
