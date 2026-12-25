//! Attributes as properties.
//!
//! An attribute is the property `jats:{set}:{name}`; the set tells whose attribute it is, for
//! elements that have no node of their own. A value with references that can't be resolved is kept
//! as XML too, as `jats:{set}-xml:{name}`.

use rescribe_core::{PropValue, Properties};

use crate::{AttrValue, Attribute, Node as JNode, Span, emit_fragment, parse_str};

/// The attributes of the element that the node stands for.
pub(super) const OWN: &str = "attr";

type Attributes = [Attribute<'static>];

pub(super) fn attr<'a>(attrs: &'a Attributes, name: &str) -> Option<std::borrow::Cow<'a, str>> {
    Some(attrs.iter().find(|a| a.name == name)?.value.text())
}

/// The property that keeps the references in the value of `attribute`, if it has any.
pub(super) fn xml_property(set: &str, attribute: &Attribute<'static>) -> Option<(String, String)> {
    let AttrValue::Mixed(_) = attribute.value else {
        return None;
    };
    let xml = emit_fragment(&[JNode::Element {
        name: "a".to_string(),
        attrs: vec![Attribute::new("a", attribute.value.clone())],
        children: Vec::new(),
        self_closing: true,
        span: Span::NONE,
    }]);
    let key = format!("jats:{set}-xml:{}", attribute.name);
    Some((key, String::from_utf8_lossy(&xml).into_owned()))
}

/// The properties for the attributes `attrs` of set `set`.
pub(super) fn properties<'a>(
    set: &'a str,
    attrs: &'a Attributes,
) -> impl Iterator<Item = (String, String)> + 'a {
    attrs.iter().flat_map(move |attribute| {
        let key = format!("jats:{set}:{}", attribute.name);
        [
            Some((key, attribute.value.to_string())),
            xml_property(set, attribute),
        ]
        .into_iter()
        .flatten()
    })
}

/// The attributes of an element being written.
pub(super) struct Written<'a> {
    set: &'a str,
    /// Where values with references are looked up.
    props: &'a Properties,
    attrs: Vec<Attribute<'static>>,
}

impl<'a> Written<'a> {
    pub(super) fn new(set: &'a str, props: &'a Properties) -> Self {
        Written {
            set,
            props,
            attrs: Vec::new(),
        }
    }

    /// Those kept as properties, in a fixed order.
    pub(super) fn kept(set: &'a str, props: &'a Properties) -> Self {
        let mut written = Written::new(set, props);
        written.add_kept();
        written
    }

    pub(super) fn add_kept(&mut self) {
        let prefix = format!("jats:{}:", self.set);
        let mut kept: Vec<(&str, &str)> = self
            .props
            .iter()
            .filter_map(|(key, value)| match value {
                PropValue::String(value) => Some((key.strip_prefix(&prefix)?, value.as_str())),
                _ => None,
            })
            .collect();
        kept.sort_unstable();
        for (name, value) in kept {
            self.set(name, value);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.attrs.is_empty()
    }

    fn has(&self, name: &str) -> bool {
        self.attrs.iter().any(|a| a.name == name)
    }

    /// Add an attribute unless there is one of that name. The value is written with the references
    /// it was read with, if it still is the same.
    pub(super) fn set(&mut self, name: &str, value: &str) {
        if self.has(name) {
            return;
        }
        let kept = self
            .props
            .get_str(&format!("jats:{}-xml:{name}", self.set))
            .and_then(|xml| {
                let (tree, _) = parse_str(xml);
                Some(tree.root()?.attrs()?.first()?.value.clone())
            })
            .filter(|kept| kept.text() == value);
        self.attrs.push(Attribute::new(
            name.to_string(),
            kept.unwrap_or_else(|| value.to_string().into()),
        ));
    }

    pub(super) fn into_vec(self) -> Vec<Attribute<'static>> {
        self.attrs
    }
}
