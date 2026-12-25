//! AST↔`rescribe::Document` translation for the native format.
//!
//! The first `content` section that is not stray text is the document's root;
//! any further ones, which only malformed input has, become its last children.
//! A byte order mark is the property `native:bom` on the root.
//!
//! A resource's own metadata follows its `id`, `mime`, `size` and `name`; keys
//! that clash with those are written in a nested `metadata` map instead.

const BOM: &str = "native:bom";
/// Holds the metadata of a resource that would clash with its description.
const METADATA: &str = "metadata";

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

use rescribe_core::{FidelityWarning, ResourceId, Severity, WarningKind};

fn no_data(id: &ResourceId) -> FidelityWarning {
    FidelityWarning::new(
        Severity::Major,
        WarningKind::ResourceFailed(id.clone()),
        format!(
            "the native format does not hold the data of resource `{}`",
            id.as_str()
        ),
    )
}

/// Rebuild a tree bottom-up, with the nesting tracked on the heap: recursion
/// would overflow the stack on deep trees.
fn fold<'a, S, T>(
    root: &'a S,
    children: impl Fn(&'a S) -> Vec<&'a S>,
    mut build: impl FnMut(&'a S, Vec<T>) -> T,
) -> T {
    let frame = |source| (source, children(source).into_iter(), Vec::new());
    let mut ancestors = Vec::new();
    let mut current = frame(root);
    loop {
        if let Some(child) = current.1.next() {
            ancestors.push(std::mem::replace(&mut current, frame(child)));
            continue;
        }
        let built = build(current.0, current.2);
        match ancestors.pop() {
            Some(parent) => current = parent,
            None => return built,
        }
        current.2.push(built);
    }
}

#[cfg(feature = "reader-ast")]
mod read {
    use super::{BOM, METADATA, fold, no_data};
    use crate::{NativeItem, NativeNode, NativeProp, NativeResource, NativeValue};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
        Properties, Resource, ResourceId, ResourceMap, Severity, Span, WarningKind,
    };
    use rescribe_std::node;
    use std::collections::HashMap;

    /// Parse native format input into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse native format input into a document with options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (native, diagnostics) = crate::parse(input);
        let mut warnings: Vec<_> = diagnostics
            .into_iter()
            .map(|d| {
                simplified(d.code, d.message).at(Span {
                    start: d.span.start,
                    end: d.span.end,
                })
            })
            .collect();

        let mut roots: Vec<&NativeNode> = native
            .items
            .iter()
            .filter_map(|item| match item {
                NativeItem::Content(node) => Some(node),
                _ => None,
            })
            .collect();
        let mut content = match roots.iter().position(|root| !root.is_stray()) {
            Some(i) => to_node(roots.remove(i), &mut warnings),
            None => Node::new(node::DOCUMENT),
        };
        for root in roots {
            if !root.is_stray() {
                warnings.push(
                    simplified(
                        "native::extra-content",
                        "a document has one root: the later one became its child",
                    )
                    .at(Span {
                        start: root.span.start,
                        end: root.span.end,
                    }),
                );
            }
            content.children.push(to_node(root, &mut warnings));
        }
        if native.bom {
            content.props.set(BOM, true);
        }

        let mut metadata = Properties::new();
        for (key, value) in to_props(native.metadata(), &mut warnings) {
            metadata.set(key, value);
        }
        let mut resources = ResourceMap::new();
        for native in native.resources() {
            let (id, resource) = to_resource(native, &mut warnings);
            if resources.insert(id.clone(), resource).is_some() {
                warnings.push(simplified(
                    "native::duplicate-resource",
                    format!(
                        "only the last resource with the id `{}` is kept",
                        id.as_str()
                    ),
                ));
            }
        }

        let document = Document {
            content,
            resources,
            metadata,
            source: None,
        };
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    fn simplified(code: &str, message: impl Into<String>) -> FidelityWarning {
        FidelityWarning::new(
            Severity::Minor,
            WarningKind::Simplified(code.to_string()),
            message,
        )
    }

    fn to_resource(
        native: &NativeResource,
        warnings: &mut Vec<FidelityWarning>,
    ) -> (ResourceId, Resource) {
        let id = native
            .id()
            .map_or_else(ResourceId::new, ResourceId::from_string);
        if native.size() != Some(0) {
            warnings.push(no_data(&id));
        }
        let mut resource = Resource::new(native.mime_type().unwrap_or_default(), Vec::new());
        for (key, value) in to_props(&native.props, warnings) {
            match (key.as_str(), value) {
                ("id" | "mime", PropValue::String(_)) | ("size", _) => {}
                ("name", PropValue::String(name)) => resource.name = Some(name),
                (METADATA, PropValue::Map(map)) => {
                    for (key, value) in map {
                        resource.metadata.set(key, value);
                    }
                }
                (_, value) => resource.metadata.set(key, value),
            }
        }
        (id, resource)
    }

    fn to_node(native: &NativeNode, warnings: &mut Vec<FidelityWarning>) -> Node {
        fold(
            native,
            |native| native.children.iter().collect(),
            |native, children| {
                let mut node = Node::new(native.kind.as_str());
                for (key, value) in to_props(&native.props, warnings) {
                    node.props.set(key, value);
                }
                node.children = children;
                node
            },
        )
    }

    fn to_props<'a>(
        props: impl IntoIterator<Item = &'a NativeProp>,
        warnings: &mut Vec<FidelityWarning>,
    ) -> HashMap<String, PropValue> {
        let values = props
            .into_iter()
            .map(|prop| (prop, to_prop_value(&prop.value, warnings)))
            .collect();
        unique(values, warnings)
    }

    /// The IR holds one value per key: the last one wins. The parser stores
    /// unexpected tokens under the empty key; those are joined.
    fn unique(
        props: Vec<(&NativeProp, PropValue)>,
        warnings: &mut Vec<FidelityWarning>,
    ) -> HashMap<String, PropValue> {
        let mut map: HashMap<String, PropValue> = HashMap::new();
        for (prop, value) in props {
            match (map.get_mut(&prop.key), value) {
                (Some(PropValue::String(all)), PropValue::String(more)) if prop.key.is_empty() => {
                    all.push(' ');
                    all.push_str(&more);
                }
                (previous, value) => {
                    if previous.is_some() {
                        warnings.push(
                            simplified(
                                "native::duplicate-key",
                                format!("only the last value of `{}` is kept", prop.key),
                            )
                            .at(Span {
                                start: prop.span.start,
                                end: prop.span.end,
                            }),
                        );
                    }
                    map.insert(prop.key.clone(), value);
                }
            }
        }
        map
    }

    fn to_prop_value(value: &NativeValue, warnings: &mut Vec<FidelityWarning>) -> PropValue {
        fold(
            value,
            |value| match value {
                NativeValue::List(items) => items.iter().collect(),
                NativeValue::Map(props) => props.iter().map(|p| &p.value).collect(),
                _ => Vec::new(),
            },
            |value, nested| match value {
                NativeValue::String(s) => PropValue::String(s.clone()),
                NativeValue::Int(i) => PropValue::Int(*i),
                NativeValue::Float(f) => PropValue::Float(*f),
                NativeValue::Bool(b) => PropValue::Bool(*b),
                NativeValue::List(_) => PropValue::List(nested),
                NativeValue::Map(props) => {
                    PropValue::Map(unique(props.iter().zip(nested).collect(), warnings))
                }
            },
        )
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::{BOM, METADATA, fold, no_data};
    use crate::{NativeDoc, NativeItem, NativeNode, NativeProp, NativeResource, NativeValue, Span};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Resource, ResourceId, Severity, WarningKind,
    };

    /// Emit a document to native format.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document to native format with options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut warnings = Vec::new();
        if doc.source.is_some() {
            warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::FeatureLost("source".to_string()),
                "the native format does not hold what is known about the source document",
            ));
        }
        let mut items = Vec::new();
        if !doc.metadata.is_empty() {
            items.push(NativeItem::Metadata {
                props: from_props(doc.metadata.iter()),
                span: Span::NONE,
            });
        }
        let mut has_spans = false;
        let mut content = from_node(&doc.content, &mut has_spans);
        if has_spans {
            warnings.push(FidelityWarning::new(
                Severity::Info,
                WarningKind::FeatureLost("span".to_string()),
                "the native format does not hold the source positions of nodes",
            ));
        }
        let bom = doc.content.props.get_bool(BOM) == Some(true);
        if bom {
            content.props.retain(|prop| prop.key != BOM);
        }
        items.push(NativeItem::Content(content));
        if !doc.resources.is_empty() {
            let mut resources: Vec<_> = doc.resources.iter().collect();
            resources.sort_by_key(|(id, _)| id.as_str());
            warnings.extend(
                resources
                    .iter()
                    .filter(|(_, resource)| !resource.data.is_empty())
                    .map(|(id, _)| no_data(id)),
            );
            items.push(NativeItem::Resources {
                resources: resources
                    .into_iter()
                    .map(|(id, resource)| from_resource(id, resource))
                    .collect(),
                span: Span::NONE,
            });
        }
        let native = NativeDoc {
            items,
            bom,
            span: Span::NONE,
        };
        Ok(ConversionResult::with_warnings(
            crate::build(&native).into_bytes(),
            warnings,
        ))
    }

    fn from_resource(id: &ResourceId, resource: &Resource) -> NativeResource {
        let mut native = NativeResource::new(
            id.as_str(),
            resource.mime_type.as_str(),
            resource.data.len(),
        );
        if let Some(name) = &resource.name {
            let name = NativeValue::String(name.clone());
            native.props.push(NativeProp::new("name", name));
        }
        let (clashing, own): (Vec<_>, Vec<_>) = from_props(resource.metadata.iter())
            .into_iter()
            .partition(|prop| {
                matches!(
                    prop.key.as_str(),
                    "id" | "mime" | "size" | "name" | METADATA
                )
            });
        native.props.extend(own);
        if !clashing.is_empty() {
            let nested = NativeValue::Map(clashing);
            native.props.push(NativeProp::new(METADATA, nested));
        }
        native
    }

    fn from_node(node: &Node, has_spans: &mut bool) -> NativeNode {
        fold(
            node,
            |node| node.children.iter().collect(),
            |node, children| {
                *has_spans |= node.span.is_some();
                NativeNode {
                    kind: node.kind.as_str().to_string(),
                    props: from_props(node.props.iter()),
                    children,
                    span: Span::NONE,
                }
            },
        )
    }

    fn from_props<'a>(props: impl Iterator<Item = (&'a String, &'a PropValue)>) -> Vec<NativeProp> {
        sorted(props)
            .into_iter()
            .map(|(key, value)| NativeProp::new(key.as_str(), from_prop_value(value)))
            .collect()
    }

    /// The IR's properties are unordered; sorting makes the output
    /// deterministic.
    fn sorted<'a>(
        props: impl Iterator<Item = (&'a String, &'a PropValue)>,
    ) -> Vec<(&'a String, &'a PropValue)> {
        let mut props: Vec<_> = props.collect();
        props.sort_by_key(|(key, _)| *key);
        props
    }

    fn from_prop_value(value: &PropValue) -> NativeValue {
        fold(
            value,
            |value| match value {
                PropValue::List(items) => items.iter().collect(),
                PropValue::Map(map) => sorted(map.iter()).into_iter().map(|(_, v)| v).collect(),
                _ => Vec::new(),
            },
            |value, nested| match value {
                PropValue::String(s) => NativeValue::String(s.clone()),
                PropValue::Int(i) => NativeValue::Int(*i),
                PropValue::Float(f) => NativeValue::Float(*f),
                PropValue::Bool(b) => NativeValue::Bool(*b),
                PropValue::List(_) => NativeValue::List(nested),
                PropValue::Map(map) => NativeValue::Map(
                    sorted(map.iter())
                        .into_iter()
                        .zip(nested)
                        .map(|((key, _), value)| NativeProp::new(key.as_str(), value))
                        .collect(),
                ),
            },
        )
    }
}

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use rescribe_core::{Document, Node, PropValue, Resource, SourceInfo};
    use rescribe_std::node;
    use std::collections::HashMap;

    fn emit_str(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    fn codes(warnings: &[FidelityWarning]) -> Vec<&str> {
        warnings
            .iter()
            .map(|w| match &w.kind {
                WarningKind::Simplified(name) | WarningKind::FeatureLost(name) => name.as_str(),
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn names_escapes_and_types_round_trip() {
        let map = HashMap::from([
            ("b".to_string(), PropValue::Bool(true)),
            ("a".to_string(), PropValue::Float(1.0)),
        ]);
        let node = Node::new("html:div")
            .prop("style:align", "center")
            .prop("content", "a\n\\\"b\"")
            .prop("level", 2)
            .prop("digits", "2")
            .prop(
                "list",
                PropValue::List(vec![PropValue::Int(1), PropValue::Map(map)]),
            );
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).child(node));
        let parsed = parse(&emit_str(&doc)).unwrap();
        assert!(parsed.warnings.is_empty());
        assert_eq!(parsed.value.content, doc.content);
    }

    #[test]
    fn malformed_input_is_reported() {
        let result = parse("Document { document() [ ?? ]").unwrap();
        assert_eq!(result.value.content.children.len(), 1);
        assert_eq!(result.warnings.len(), 2);
    }

    #[test]
    fn stray_text_does_not_replace_the_root() {
        let doc = parse("junk Document { content: document() [ a() ] }")
            .unwrap()
            .value;
        let kinds: Vec<_> = doc
            .content
            .children
            .iter()
            .map(|n| n.kind.as_str())
            .collect();
        assert_eq!(doc.content.kind.as_str(), node::DOCUMENT);
        assert_eq!(kinds, ["a", node::RAW_INLINE]);
    }

    #[test]
    fn a_second_root_is_reported() {
        let result = parse("Document { content: a() content: b() }").unwrap();
        assert_eq!(result.value.content.kind.as_str(), "a");
        assert_eq!(result.value.content.children[0].kind.as_str(), "b");
        assert_eq!(codes(&result.warnings), ["native::extra-content"]);
    }

    #[test]
    fn resource_descriptions_that_are_not_strings_are_kept() {
        let input = "Document { resources: [ Resource { id: 7, mime: 8, size: 0 } ] }";
        let doc = parse(input).unwrap().value;
        let resource = doc.resources.values().next().unwrap();
        assert_eq!(resource.metadata.get_int("id"), Some(7));
        assert_eq!(resource.metadata.get_int("mime"), Some(8));
    }

    #[test]
    fn a_byte_order_mark_round_trips() {
        let doc = parse("\u{feff}Document { content: document() }").unwrap();
        assert!(doc.warnings.is_empty());
        assert_eq!(doc.value.content.kind.as_str(), node::DOCUMENT);
        let output = emit_str(&doc.value);
        assert!(output.starts_with("\u{feff}Document {"));
        assert!(!output.contains(BOM));
    }

    #[test]
    fn repeated_keys_are_reported_and_stray_text_is_joined() {
        let result = parse("Document { a( { k: 1, k: { x: 1, x: 2 } } ? ! ) }").unwrap();
        let props = &result.value.content.props;
        assert_eq!(props.get_str(""), Some("? !"));
        let codes = codes(&result.warnings);
        let duplicates = codes.iter().filter(|c| **c == "native::duplicate-key");
        assert_eq!(duplicates.count(), 2);
    }

    #[test]
    fn resource_metadata_does_not_clash_with_the_description() {
        let mut resource = Resource::new("image/png", Vec::new());
        resource.name = Some("n".to_string());
        for key in ["id", "name", METADATA, "width"] {
            resource.metadata.set(key, 5);
        }
        let mut doc = Document::new();
        let id = doc.embed(resource);
        let parsed = parse(&emit_str(&doc)).unwrap();
        assert!(parsed.warnings.is_empty());
        let resource = parsed.value.resource(&id).unwrap();
        assert_eq!(resource.name.as_deref(), Some("n"));
        assert_eq!(resource.mime_type, "image/png");
        for key in ["id", "name", METADATA, "width"] {
            assert_eq!(resource.metadata.get_int(key), Some(5), "{key}");
        }
    }

    #[test]
    fn what_the_format_cannot_hold_is_reported() {
        let mut doc = Document::new().with_source(SourceInfo {
            format: "html".to_string(),
            metadata: Default::default(),
        });
        doc.content.span = Some(rescribe_core::Span { start: 0, end: 1 });
        assert_eq!(codes(&emit(&doc).unwrap().warnings), ["source", "span"]);
    }
}
