//! AST↔`rescribe::Document` translation, gated behind the `rescribe` feature.
//!
//! Translates `tei_fmt::TeiDoc` (this crate's own standalone TEI/XML AST)
//! to and from rescribe's `Document` IR. Supports common TEI P5 elements
//! used in digital humanities. This module only ever calls into
//! `crate::parse`/`crate::emit`/`crate::emit_fragment` — it never tokenizes,
//! parses, or emits TEI/XML bytes itself.

#[cfg(all(feature = "reader-ast", feature = "rescribe"))]
pub mod read {
    use std::collections::{BTreeMap, HashMap};

    use crate::{AttrPart, AttrValue, Node as TNode};

    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, PropValue, Properties,
        Severity, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse TEI XML into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        Ok(translate(crate::parse_str(input)))
    }

    /// Parse TEI XML that isn't decoded yet, in the encoding that it declares.
    pub fn parse_bytes(input: &[u8]) -> Result<ConversionResult<Document>, ParseError> {
        Ok(translate(crate::parse::parse(input)))
    }

    fn translate(
        (doc, diagnostics): (crate::TeiDoc, Vec<crate::Diagnostic>),
    ) -> ConversionResult<Document> {
        let warnings = diagnostics
            .into_iter()
            .map(|d| {
                let severity = match d.code {
                    "tei::undeclared-entity" | "tei::attribute-declarations" => Severity::Minor,
                    _ => Severity::Major,
                };
                FidelityWarning::new(
                    severity,
                    WarningKind::FeatureLost("xml-parse-error".to_string()),
                    format!("TEI XML parse error: {}", d.message),
                )
            })
            .collect();
        let mut cx = Context {
            metadata: Properties::new(),
            warnings,
            entity_text: 0,
        };

        let mut children = Vec::new();
        let (mut prolog, mut epilog) = (String::new(), String::new());
        let mut root_seen = false;
        for top in &doc.nodes {
            match top {
                TNode::Element { .. } => {
                    root_seen = true;
                    children.extend(convert_children(
                        std::slice::from_ref(top),
                        Scope::ROOT,
                        &mut cx,
                    ));
                }
                // Another one is ignored, which the parser has diagnosed.
                TNode::Doctype { content, .. } => {
                    if !root_seen && !cx.metadata.contains("tei:doctype") {
                        cx.metadata.set("tei:doctype", content.clone());
                    }
                }
                // Misplaced content, which the parser has diagnosed.
                TNode::Text { .. } | TNode::Cdata { .. } | TNode::EntityRef { .. } => {
                    let text = match top {
                        TNode::EntityRef {
                            name,
                            replacement: None,
                            ..
                        } => format!("&{name};"),
                        _ => top.text_content(),
                    };
                    if !is_blank(&text) {
                        children.push(
                            Node::new(node::PARAGRAPH)
                                .child(Node::new(node::TEXT).prop(prop::CONTENT, text)),
                        );
                    }
                }
                TNode::Comment { .. } | TNode::ProcessingInstruction { .. } | TNode::Raw { .. } => {
                    let out = if root_seen { &mut epilog } else { &mut prolog };
                    out.push_str(&raw_xml(std::slice::from_ref(top)));
                }
            }
        }
        for (key, xml) in [("tei:prolog", prolog), ("tei:epilog", epilog)] {
            if !xml.is_empty() {
                cx.metadata.set(key, xml);
            }
        }

        let document = Document {
            content: Node::new(node::DOCUMENT).children(children),
            resources: Default::default(),
            metadata: cx.metadata,
            source: None,
        };
        ConversionResult::with_warnings(document, cx.warnings)
    }

    /// The metadata that [`parse`] finds in a `<teiHeader>`, given the document's doctype.
    pub(super) fn header_metadata(header: &str, doctype: Option<&str>) -> Properties {
        let doctype = doctype.map_or(String::new(), |content| format!("<!DOCTYPE {content}>"));
        translate(crate::parse_str(&(doctype + header)))
            .value
            .metadata
    }

    type Attrs = [(String, AttrValue<'static>)];

    /// What is collected while the tree is walked.
    struct Context {
        metadata: Properties,
        warnings: Vec<FidelityWarning>,
        /// Length of the entity replacements copied so far.
        entity_text: usize,
    }

    /// Limits [`Context::entity_text`]: many references to one long entity could stand for more
    /// text than fits in memory.
    const MAX_ENTITY_TEXT: usize = 1 << 24;

    /// Elements nested deeper than this are kept as raw XML, since both this translation and
    /// `Document` itself recurse.
    const MAX_DEPTH: usize = 128;

    /// What the nodes being converted are inside of.
    #[derive(Clone, Copy)]
    struct Scope<'a> {
        /// The parent element's name; empty at the top.
        parent: &'a str,
        depth: usize,
        /// In `<teiHeader>`, whose content goes to the metadata, and not already in an element of
        /// it that is captured as raw XML.
        in_header: bool,
        /// In a bibliographic reference, whose children are the fields of the citation rather
        /// than document content.
        in_biblio: bool,
    }

    impl Scope<'_> {
        const ROOT: Scope<'static> = Scope {
            parent: "",
            depth: 0,
            in_header: false,
            in_biblio: false,
        };

        fn inside<'a>(&self, name: &'a str) -> Scope<'a> {
            Scope {
                parent: name,
                depth: self.depth + 1,
                in_header: name == "teiHeader" || self.in_header && is_header_wrapper(name),
                in_biblio: if self.in_biblio {
                    is_biblio_field_wrapper(name)
                } else {
                    is_biblio_container(name, self.parent)
                },
            }
        }
    }

    fn is_blank(text: &str) -> bool {
        text.bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
    }

    /// Elements that can't contain text, so that white space in them only lays out the source.
    fn has_element_content(name: &str) -> bool {
        is_header_wrapper(name)
            || is_biblio_field_wrapper(name)
            || matches!(
                name,
                "TEI"
                    | "teiHeader"
                    | "text"
                    | "body"
                    | "front"
                    | "back"
                    | "group"
                    | "floatingText"
                    | "div"
                    | "div1"
                    | "div2"
                    | "div3"
                    | "div4"
                    | "div5"
                    | "div6"
                    | "div7"
                    | "list"
                    | "table"
                    | "row"
                    | "lg"
                    | "figure"
                    | "castList"
                    | "castGroup"
                    | "sp"
                    | "cit"
                    | "choice"
                    | "subst"
                    | "app"
                    | "epigraph"
                    | "argument"
                    | "postscript"
                    | "listBibl"
                    | "biblStruct"
                    | "keywords"
                    | "respStmt"
                    | "titlePage"
                    | "docTitle"
                    | "msDesc"
                    | "msIdentifier"
                    | "physDesc"
            )
    }

    /// Whether the blank text at `index` is content rather than laying out the source.
    fn is_significant_space(siblings: &[TNode], index: usize, parent: &str) -> bool {
        if matches!(parent, "eg" | "code") {
            return true;
        }
        let is_inline = |node: &TNode| node.name().is_none_or(|name| !is_block_element(name));
        let before = index.checked_sub(1).and_then(|i| siblings.get(i));
        let after = siblings.get(index + 1);
        !has_element_content(parent)
            && match (before, after) {
                // As in `<c> </c>`.
                (None, None) => true,
                (Some(before), Some(after)) => is_inline(before) && is_inline(after),
                // White space around all that a paragraph contains separates nothing, but around
                // what an inline element contains it can separate that from what is outside.
                (Some(node), None) | (None, Some(node)) => {
                    !is_block_element(parent) && is_inline(node)
                }
            }
    }

    fn flush_text(text: &mut String, out: &mut Vec<Node>) {
        if !text.is_empty() {
            out.push(Node::new(node::TEXT).prop(prop::CONTENT, std::mem::take(text)));
        }
    }

    fn raw_xml(nodes: &[TNode]) -> String {
        String::from_utf8_lossy(&crate::emit_fragment(nodes)).into_owned()
    }

    fn convert_children(children: &[TNode], scope: Scope<'_>, cx: &mut Context) -> Vec<Node> {
        let mut out = Vec::new();
        let mut text = String::new();
        for (i, child) in children.iter().enumerate() {
            match child {
                TNode::Text { content, .. } => {
                    if !is_blank(content) || is_significant_space(children, i, scope.parent) {
                        text.push_str(content);
                    }
                    continue;
                }
                TNode::EntityRef {
                    replacement: Some(replacement),
                    ..
                } if cx.entity_text + replacement.len() <= MAX_ENTITY_TEXT => {
                    cx.entity_text += replacement.len();
                    text.push_str(replacement);
                    continue;
                }
                _ => flush_text(&mut text, &mut out),
            }
            match child {
                TNode::Element {
                    name,
                    attrs,
                    children: kids,
                    ..
                } => {
                    if scope.depth >= MAX_DEPTH {
                        cx.warnings.push(FidelityWarning::new(
                            Severity::Minor,
                            WarningKind::Simplified("deep-nesting".to_string()),
                            format!("<{name}> is nested too deeply; kept as raw XML"),
                        ));
                        out.push(
                            Node::new(node::RAW_BLOCK)
                                .prop(prop::FORMAT, "tei")
                                .prop(prop::CONTENT, raw_xml(std::slice::from_ref(child))),
                        );
                        continue;
                    }
                    if name == "teiHeader" {
                        keep_header(child, cx);
                    }
                    let converted_kids = convert_children(kids, scope.inside(name), cx);
                    if scope.in_biblio {
                        if matches!(name.as_str(), "analytic" | "imprint") {
                            warn_dropped_attrs(name, attrs, &mut cx.warnings);
                        }
                        out.extend(convert_biblio_field(name, attrs, converted_kids));
                        continue;
                    }
                    match convert_element(name, attrs, converted_kids, scope.parent) {
                        Ok(mut node) => {
                            // Elements without a mapping of their own in the header, and markup
                            // (such as MathML) in elements modeled as a plain string.
                            if scope.in_header && !is_modeled_header_field(name) {
                                node = node.prop("tei:raw", raw_xml(std::slice::from_ref(child)));
                            } else if matches!(name.as_str(), "formula" | "eg" | "code")
                                && kids.iter().any(|kid| !matches!(kid, TNode::Text { .. }))
                            {
                                node = node.prop("tei:raw", raw_xml(kids));
                            }
                            out.push(node);
                        }
                        Err(kids) if name == "teiHeader" => {
                            extract_metadata(&kids, &mut cx.metadata);
                        }
                        Err(mut kids) => {
                            let is_part = matches!(name.as_str(), "front" | "back");
                            // `<TEI>` is at depth 0, its `<text>` at 1.
                            let is_outer = matches!(
                                (scope.depth, name.as_str()),
                                (0, "TEI") | (1, "text") | (2, "body")
                            ) || scope.depth == 2 && is_part && !kids.is_empty();
                            if is_outer {
                                keep_attrs(name, attrs, cx);
                            } else if !scope.in_header {
                                warn_dropped_attrs(name, attrs, &mut cx.warnings);
                            }
                            if is_outer && is_part {
                                for kid in &mut kids {
                                    kid.props.set("tei:part", name.clone());
                                }
                            } else if is_part {
                                cx.warnings.push(FidelityWarning::new(
                                    Severity::Minor,
                                    WarningKind::Simplified(format!("tei:{name}")),
                                    format!("<{name}> was merged into the body"),
                                ));
                            }
                            out.extend(kids);
                        }
                    }
                }
                TNode::Cdata { content, .. } => {
                    out.push(Node::new(node::TEXT).prop(prop::CONTENT, content.clone()));
                }
                TNode::EntityRef {
                    name, replacement, ..
                } => {
                    if replacement.is_some() {
                        cx.warnings.push(FidelityWarning::new(
                            Severity::Major,
                            WarningKind::Simplified("entity".to_string()),
                            format!("`&{name};` was kept as a reference: too much entity text"),
                        ));
                    }
                    out.push(
                        Node::new(node::RAW_INLINE)
                            .prop(prop::FORMAT, "tei")
                            .prop(prop::CONTENT, format!("&{name};"))
                            .prop("tei:entity", name.clone()),
                    );
                }
                // What is in the header is kept with it.
                TNode::Comment { .. } | TNode::ProcessingInstruction { .. } if scope.in_header => {}
                TNode::Comment { .. } | TNode::ProcessingInstruction { .. } => {
                    // The writer puts inline nodes in paragraphs.
                    let kind = if scope.parent.is_empty() || has_element_content(scope.parent) {
                        node::RAW_BLOCK
                    } else {
                        node::RAW_INLINE
                    };
                    out.push(
                        Node::new(kind)
                            .prop(prop::FORMAT, "tei")
                            .prop(prop::CONTENT, raw_xml(std::slice::from_ref(child))),
                    );
                }
                TNode::Doctype { .. } => cx.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::FeatureLost("doctype".to_string()),
                    format!("dropped a misplaced doctype inside <{}>", scope.parent),
                )),
                TNode::Raw { content, .. } => out.push(
                    Node::new(node::RAW_BLOCK)
                        .prop(prop::FORMAT, "tei")
                        .prop(prop::CONTENT, content.clone()),
                ),
                TNode::Text { .. } => {}
            }
        }
        flush_text(&mut text, &mut out);
        out
    }

    /// Keep a document's `<teiHeader>` as it is, for the writer.
    fn keep_header(header: &TNode, cx: &mut Context) {
        if cx.metadata.contains("tei:header") {
            cx.warnings.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::Simplified("tei:teiHeader".to_string()),
                "another <teiHeader> was merged into the document's metadata",
            ));
        } else {
            let xml = raw_xml(std::slice::from_ref(header));
            cx.metadata.set("tei:header", xml);
        }
    }

    /// Keep the attributes of an element that the writer always writes, such as `<TEI>`.
    fn keep_attrs(name: &str, attrs: &Attrs, cx: &mut Context) {
        for attr in attrs {
            let (attr_name, value) = attr;
            let key = format!("tei:{name}/@{attr_name}");
            if cx.metadata.contains(&key) {
                warn_dropped_attrs(name, std::slice::from_ref(attr), &mut cx.warnings);
            } else if key != "tei:TEI/@xmlns" || value.as_str() != "http://www.tei-c.org/ns/1.0" {
                cx.metadata.set(key, attr_prop(value));
            }
        }
    }

    /// An attribute's value as a string, or as a list of its parts if it has entity references: a
    /// string for text, and for a reference a map with the `entity`'s name and, if known, its
    /// `text`.
    fn attr_prop(value: &AttrValue<'_>) -> PropValue {
        if !value.has_entity_refs() {
            return PropValue::String(value.as_str().to_string());
        }
        let part = |part| match part {
            AttrPart::Text(text) => PropValue::String(text.to_string()),
            AttrPart::EntityRef { name, replacement } => {
                let mut map = HashMap::new();
                map.insert("entity".to_string(), PropValue::String(name.to_string()));
                if let Some(text) = replacement {
                    map.insert("text".to_string(), PropValue::String(text.to_string()));
                }
                PropValue::Map(map)
            }
        };
        PropValue::List(value.parts().map(part).collect())
    }

    fn warn_dropped_attrs(name: &str, attrs: &Attrs, warnings: &mut Vec<FidelityWarning>) {
        for (attr, _) in attrs {
            warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedProperty(format!("tei:{name}/@{attr}")),
                format!("attribute `{attr}` of <{name}> has no place in the document model"),
            ));
        }
    }

    fn get_attr<'a>(attrs: &'a Attrs, key: &str) -> Option<&'a str> {
        attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Attach an element's attributes: `xml:id` and `xml:lang` as the standard properties, and
    /// those `convert_element` gives no property of their own as `tei:attr:{name}`. A value with
    /// entity references is in `tei:attr-parts:{name}` besides.
    fn attach_attrs(element: &str, mut node: Node, attrs: &Attrs) -> Node {
        for (name, value) in attrs {
            if value.has_entity_refs() {
                node = node.prop(format!("tei:attr-parts:{name}"), attr_prop(value));
            }
            let value = value.as_str();
            let key = match name.as_str() {
                "xml:id" => prop::ID.to_string(),
                "xml:lang" => prop::LANGUAGE.to_string(),
                "n" => "tei:n".to_string(),
                "corresp" => "tei:corresp".to_string(),
                "sameAs" => "tei:same-as".to_string(),
                _ if is_modeled_attr(element, name, value) => continue,
                _ => format!("tei:attr:{name}"),
            };
            node = node.prop(key, value);
        }
        node
    }

    /// Whether `convert_element` or `convert_biblio_field` keeps this attribute.
    fn is_modeled_attr(element: &str, attr: &str, value: &str) -> bool {
        match (element, attr) {
            ("p" | "div" | "div1" | "div2" | "div3" | "div4" | "div5" | "div6", "rend") => {
                align_from_rend(value).is_some()
            }
            ("list", "rend") => value == "numbered",
            ("cell", "rend") => value == "header",
            ("formula", "type") => value == "inline",
            ("hi", "rend")
            | ("list", "type")
            | ("language", "ident")
            | ("change" | "date", "when")
            | ("gap", "reason" | "extent")
            | ("space", "extent")
            | ("num", "value")
            | ("measure", "unit" | "quantity")
            | ("milestone", "unit")
            | ("title", "level")
            | ("ref" | "ptr", "target")
            | ("graphic", "url" | "width" | "height")
            | ("cell", "cols" | "rows")
            | ("note", "place" | "type") => true,
            _ => false,
        }
    }

    /// Map a `rend` value that denotes paragraph/heading alignment (as opposed
    /// to character-level formatting handled by `<hi>`) to the standard
    /// `style:align` property value. Returns `None` for anything else so the
    /// caller can fall back to raw-preserving the literal `rend` string.
    fn align_from_rend(rend: &str) -> Option<&'static str> {
        match rend {
            "center" | "centre" => Some("center"),
            "right" => Some("right"),
            "left" => Some("left"),
            "justify" | "justified" => Some("justify"),
            _ => None,
        }
    }

    /// A generic inline "wrapper" element: TEI markup that has no dedicated IR
    /// node kind but must still round-trip losslessly. Represented as a `span`
    /// tagged with the original element name (`tei:tag`) per the raw-
    /// preservation pattern — this is exactly what `span` exists for.
    fn generic_span(name: &str, children: Vec<Node>) -> Node {
        Node::new(node::SPAN)
            .prop("tei:tag", name.to_string())
            .children(children)
    }

    /// A generic block-level "wrapper" element: the block-level counterpart to
    /// [`generic_span`]. TEI markup with no dedicated IR node kind, but whose
    /// content model is block-shaped in TEI (per [`is_block_element`]) rather
    /// than running inline text — represented as a `div` tagged with the
    /// original element name (`tei:tag`) so the writer can re-emit the exact
    /// tag rather than `<p>`-wrapping a bare span, which would misrepresent an
    /// unrecognized block element as an inline one.
    fn generic_div(name: &str, children: Vec<Node>) -> Node {
        Node::new(node::DIV)
            .prop("tei:tag", name.to_string())
            .children(children)
    }

    /// Known TEI block-level elements — the block-level counterpart to
    /// html-fmt's `is_block_element` allow-list. Used only by the
    /// catch-all fallback in [`convert_element`] to decide whether an element
    /// name this reader doesn't specifically recognize should become a
    /// [`generic_div`] (block position) or a [`generic_span`] (inline
    /// position); every element `convert_element` already gives dedicated
    /// handling to never reaches the catch-all, so this list exists purely to
    /// classify the *unrecognized* remainder — it deliberately includes both
    /// this reader's own recognized block vocabulary (as a cross-reference) and
    /// additional TEI P5 elements that are unambiguously block-shaped but have
    /// no dedicated IR mapping yet (front-matter and manuscript-description
    /// apparatus in particular).
    pub(crate) fn is_block_element(tag: &str) -> bool {
        matches!(
            tag,
            // Divisions / structural grouping
            "div" | "div1"
                | "div2"
                | "div3"
                | "div4"
                | "div5"
                | "div6"
                | "div7"
                | "group"
                | "floatingText"
                // Paragraph-shaped block content
                | "p"
                | "ab"
                | "head"
                | "speaker"
                | "stage"
                | "byline"
                | "dateline"
                | "salute"
                | "signed"
                | "trailer"
                | "opener"
                | "closer"
                | "postscript"
                | "argument"
                | "epigraph"
                | "l"
                // Lists / tables / drama
                | "list"
                | "item"
                | "gloss"
                | "table"
                | "row"
                | "cell"
                | "castList"
                | "castItem"
                // Quotes / verse
                | "quote"
                | "cit"
                | "lg"
                // Figures / code listings
                | "figure"
                | "figDesc"
                | "eg"
                // Notes (block-shaped at block-dispatch position)
                | "note"
                // Bibliography
                | "listBibl"
                | "biblStruct"
                | "biblFull"
                | "analytic"
                | "monogr"
                | "series"
                | "imprint"
                // Manuscript description / title page apparatus
                | "msContents"
                | "msItem"
                | "msIdentifier"
                | "physDesc"
                | "objectDesc"
                | "supportDesc"
                | "handDesc"
                | "handNote"
                | "typeDesc"
                | "layoutDesc"
                | "layout"
                | "scriptDesc"
                | "decoDesc"
                | "decoNote"
                | "additions"
                | "bindingDesc"
                | "binding"
                | "sealDesc"
                | "seal"
                | "accMat"
                | "provenance"
                | "acquisition"
                | "condition"
                | "recordHist"
                | "source"
                | "sourceDoc"
                | "history"
                | "titlePage"
                | "docTitle"
                | "titlePart"
                | "docAuthor"
                | "docDate"
                | "docEdition"
                | "docImprint"
                | "imprimatur"
                | "performance"
        )
    }

    /// Parts of the header that only group others; their children are read one by one.
    fn is_header_wrapper(name: &str) -> bool {
        matches!(
            name,
            "fileDesc"
                | "titleStmt"
                | "publicationStmt"
                | "sourceDesc"
                | "profileDesc"
                | "revisionDesc"
                | "textClass"
                | "langUsage"
        )
    }

    /// Header elements that `extract_metadata` turns into metadata fields. The others are kept as
    /// raw XML.
    fn is_modeled_header_field(name: &str) -> bool {
        matches!(
            name,
            "author"
                | "editor"
                | "publisher"
                | "idno"
                | "language"
                | "abstract"
                | "keywords"
                | "change"
                | "title"
        )
    }

    /// Convert one TEI element, given its converted children. Gives the children back for an
    /// element without a node of its own: a wrapper around other content.
    fn convert_element(
        name: &str,
        attrs: &Attrs,
        children: Vec<Node>,
        parent: &str,
    ) -> Result<Node, Vec<Node>> {
        let rend = get_attr(attrs, "rend");
        let target = get_attr(attrs, "target");
        let url = get_attr(attrs, "url");
        let type_attr = get_attr(attrs, "type");

        let node = match name {
            // Document structure
            "TEI" | "text" | "body" | "front" | "back" => return Err(children),
            // Handled by the caller (`convert_children`) via `extract_metadata`.
            "teiHeader" => return Err(children),
            _ if is_header_wrapper(name) => return Err(children),

            // teiHeader metadata leaves: tagged so `extract_metadata` can find
            // them regardless of which wrapper they were nested under.
            "author" => Ok(generic_span("author", children)),
            "editor" => Ok(generic_span("editor", children)),
            "publisher" => Ok(generic_span("publisher", children)),
            "idno" => Ok(generic_span("idno", children)),
            "language" => {
                let mut n = generic_span("language", children);
                if let Some(ident) = get_attr(attrs, "ident") {
                    n = n.prop("tei:ident", ident.to_string());
                }
                Ok(n)
            }
            "abstract" => Ok(generic_span("abstract", children)),
            "keywords" => Ok(generic_span("keywords", children)),
            "change" => {
                let mut n = generic_span("change", children);
                if let Some(when) = get_attr(attrs, "when") {
                    n = n.prop("tei:when", when.to_string());
                }
                Ok(n)
            }
            // Divisions
            "div" | "div1" | "div2" | "div3" | "div4" | "div5" | "div6" => {
                let mut n = Node::new(node::DIV).children(children);
                if name != "div" {
                    n = n.prop("tei:tag", name.to_string());
                }
                if let Some(align) = rend.and_then(align_from_rend) {
                    n = n.prop(prop::STYLE_ALIGN, align);
                }
                Ok(n)
            }

            // Headings
            "head" => {
                let level = match parent {
                    "div1" | "div" => 1,
                    "div2" => 2,
                    "div3" => 3,
                    "div4" => 4,
                    "div5" => 5,
                    "div6" => 6,
                    _ => 2,
                };
                Ok(Node::new(node::HEADING)
                    .prop(prop::LEVEL, level as i64)
                    .children(children))
            }

            // Paragraphs
            "p" => {
                let mut n = Node::new(node::PARAGRAPH).children(children);
                if let Some(align) = rend.and_then(align_from_rend) {
                    n = n.prop(prop::STYLE_ALIGN, align);
                }
                Ok(n)
            }

            // Anonymous block
            "ab" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:tag", "ab")
                .children(children)),

            // Drama / speech
            "sp" => Ok(Node::new(node::DIV)
                .prop("tei:type", "sp")
                .children(children)),
            "speaker" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "speaker")
                .children(children)),
            "stage" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "stage")
                .children(children)),
            "castList" => Ok(Node::new(node::LIST)
                .prop("tei:type", "castList")
                .children(children)),
            "castItem" => Ok(Node::new(node::LIST_ITEM)
                .prop("tei:tag", "castItem")
                .children(children)),

            // Prefatory / documentary structure blocks
            "epigraph" => Ok(Node::new(node::DIV)
                .prop("tei:type", "epigraph")
                .children(children)),
            "argument" => Ok(Node::new(node::DIV)
                .prop("tei:type", "argument")
                .children(children)),
            "byline" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "byline")
                .children(children)),
            "dateline" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "dateline")
                .children(children)),
            "salute" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "salute")
                .children(children)),
            "signed" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "signed")
                .children(children)),
            "trailer" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "trailer")
                .children(children)),
            // Bibliography. `<listBibl>` is a bibliography container; its own
            // `<head>` (e.g. "References") is handled by the `"head"` arm above
            // like any other block's title, so by the time we get here
            // `children` is already a mix of the resulting `HEADING` (if any)
            // and `bibliography_entry` nodes (each `<bibl>`/`<biblStruct>` child
            // was converted through `build_bibliography_entry` before reaching
            // here, via `convert_children`'s `in_biblio` threading — see
            // `is_biblio_container`).
            "listBibl" => Ok(Node::new(node::BIBLIOGRAPHY).children(children)),
            // A `<biblStruct>` reached here always has `convert_children` having
            // already run over its own children with `in_biblio = true` (per
            // `is_biblio_container`, which admits `<biblStruct>` unconditionally
            // — unlike `<bibl>`, it has no other common use), so `children` is
            // already the fully-built field/nested-entry/date-marker list
            // `build_bibliography_entry` assembles.
            "biblStruct" => Ok(build_bibliography_entry("biblStruct", attrs, children)),
            // `<bibl>` is TEI's loose, mixed-content citation form — but it is
            // also legitimately used as a lightweight inline citation/
            // attribution *outside* a bibliography list (e.g. `<cit><quote>…
            // </quote><bibl>…</bibl></cit>` — see the `int-cit-bibl` fixture).
            // Only elevate it to a full `bibliography_entry` when it is a direct
            // child of `<listBibl>` (see `is_biblio_container`, which this arm
            // must agree with exactly); anywhere else, keep it a
            // `span`.
            "bibl" => {
                if parent == "listBibl" {
                    Ok(build_bibliography_entry("bibl", attrs, children))
                } else {
                    Ok(generic_span("bibl", children))
                }
            }

            // Editorial intervention: empty (or near-empty) constructs.
            "gap" => {
                let mut n = generic_span("gap", children);
                if let Some(reason) = get_attr(attrs, "reason") {
                    n = n.prop("tei:reason", reason.to_string());
                }
                if let Some(extent) = get_attr(attrs, "extent") {
                    n = n.prop("tei:extent", extent.to_string());
                }
                Ok(n)
            }
            "space" => {
                let mut n = generic_span("space", children);
                if let Some(extent) = get_attr(attrs, "extent") {
                    n = n.prop("tei:extent", extent.to_string());
                }
                Ok(n)
            }

            // Lists
            "list" => {
                let ordered = rend == Some("numbered") || type_attr == Some("ordered");
                let mut n = Node::new(node::LIST)
                    .prop(prop::ORDERED, ordered)
                    .children(children);
                if let Some(t) = type_attr {
                    n = n.prop("tei:type", t.to_string());
                }
                Ok(n)
            }
            "item" => Ok(Node::new(node::LIST_ITEM).children(children)),
            "label" if parent == "list" => Ok(Node::new(node::LIST_ITEM)
                .prop("tei:tag", "label")
                .children(children)),

            // Glossary/definition lists (block form) vs. inline gloss span.
            "gloss" => {
                if matches!(
                    parent,
                    "body"
                        | "div"
                        | "div1"
                        | "div2"
                        | "div3"
                        | "div4"
                        | "div5"
                        | "div6"
                        | "front"
                        | "back"
                        | ""
                ) {
                    Ok(Node::new(node::DEFINITION_LIST).children(children))
                } else {
                    Ok(generic_span("gloss", children))
                }
            }
            "term" => Ok(Node::new(node::DEFINITION_TERM).children(children)),
            "def" => Ok(Node::new(node::DEFINITION_DESC).children(children)),
            "desc" => Ok(Node::new(node::DEFINITION_DESC)
                .prop("tei:tag", "desc")
                .children(children)),

            // Block quote / cited quotation
            "quote" => Ok(Node::new(node::BLOCKQUOTE).children(children)),
            "cit" => Ok(Node::new(node::BLOCKQUOTE)
                .prop("tei:tag", "cit")
                .children(children)),

            // Poetry/verse
            "lg" => Ok(Node::new(node::DIV)
                .prop("tei:type", "verse")
                .children(children)),
            "l" => Ok(Node::new(node::PARAGRAPH)
                .prop("tei:type", "line")
                .children(children)),

            // Code: `<eg>` is a block-level example listing; `<code>` is an
            // inline (or short block) fragment of computer code.
            "eg" => {
                let text = extract_text(&children);
                Ok(Node::new(node::CODE_BLOCK).prop(prop::CONTENT, text))
            }
            "code" => {
                let text = extract_text(&children);
                Ok(Node::new(node::CODE).prop(prop::CONTENT, text))
            }

            // Highlighting (inline formatting)
            "hi" => match rend {
                Some("bold") | Some("b") => Ok(Node::new(node::STRONG).children(children)),
                Some("italic") | Some("i") | Some("it") => {
                    Ok(Node::new(node::EMPHASIS).children(children))
                }
                Some("underline") | Some("u") => Ok(Node::new(node::UNDERLINE).children(children)),
                Some("strike") | Some("strikethrough") => {
                    Ok(Node::new(node::STRIKEOUT).children(children))
                }
                Some("sup") | Some("superscript") => {
                    Ok(Node::new(node::SUPERSCRIPT).children(children))
                }
                Some("sub") | Some("subscript") => {
                    Ok(Node::new(node::SUBSCRIPT).children(children))
                }
                Some("sc") | Some("smallcaps") => {
                    Ok(Node::new(node::SMALL_CAPS).children(children))
                }
                other => {
                    let mut n = Node::new(node::EMPHASIS).children(children);
                    // Preserve an unrecognized `rend` value raw rather than
                    // silently coercing it to plain emphasis.
                    if let Some(r) = other {
                        n = n.prop("tei:rend", r.to_string());
                    }
                    Ok(n)
                }
            },

            // Semantic highlighting
            "emph" => Ok(Node::new(node::EMPHASIS)
                .prop("tei:tag", "emph")
                .children(children)),
            "foreign" => Ok(generic_span("foreign", children)),
            "title" => {
                // Could be in metadata or inline, depending on ancestry.
                if matches!(parent, "titleStmt" | "teiHeader") {
                    let title = extract_text(&children);
                    if title.is_empty() {
                        return Err(children);
                    } else {
                        // Extraction happens via `extract_metadata` walking the
                        // converted `teiHeader` subtree, so just surface the
                        // heading-shaped node here; `extract_metadata` looks
                        // for `HEADING` nodes.
                        Ok(Node::new(node::HEADING)
                            .prop(prop::LEVEL, 1i64)
                            .children(children))
                    }
                } else {
                    // Inline bibliographic title reference — not emphasis.
                    let mut n = generic_span("title", children);
                    if let Some(lvl) = get_attr(attrs, "level") {
                        n = n.prop("tei:level", lvl.to_string());
                    }
                    Ok(n)
                }
            }

            // Named entities and editorial apparatus: generic inline spans that
            // round-trip via `tei:tag`, with a handful of format-specific
            // attributes worth preserving explicitly.
            "persName" | "placeName" | "orgName" | "name" | "seg" | "w" | "pc" | "choice"
            | "orig" | "reg" | "sic" | "corr" | "add" | "del" | "supplied" | "unclear" | "abbr"
            | "expan" => Ok(generic_span(name, children)),
            "date" => {
                let mut n = generic_span("date", children);
                if let Some(when) = get_attr(attrs, "when") {
                    n = n.prop("tei:when", when.to_string());
                }
                Ok(n)
            }
            "num" => {
                let mut n = generic_span("num", children);
                if let Some(value) = get_attr(attrs, "value") {
                    n = n.prop("tei:value", value.to_string());
                }
                Ok(n)
            }
            "measure" => {
                let mut n = generic_span("measure", children);
                if let Some(unit) = get_attr(attrs, "unit") {
                    n = n.prop("tei:unit", unit.to_string());
                }
                if let Some(quantity) = get_attr(attrs, "quantity") {
                    n = n.prop("tei:quantity", quantity.to_string());
                }
                Ok(n)
            }
            "anchor" => Ok(generic_span("anchor", children)),
            "milestone" => {
                let mut n = generic_span("milestone", children);
                if let Some(unit) = get_attr(attrs, "unit") {
                    n = n.prop("tei:unit", unit.to_string());
                }
                Ok(n)
            }

            // Links
            "ref" | "ptr" => {
                let mut n = Node::new(node::LINK).children(children);
                if name == "ptr" {
                    n = n.prop("tei:tag", "ptr");
                }
                if let Some(t) = target {
                    n = n.prop(prop::URL, t.to_string());
                }
                Ok(n)
            }

            // Figures
            "figure" => Ok(Node::new(node::FIGURE).children(children)),
            "figDesc" => Ok(Node::new("figcaption")
                .prop("html:tag", "figcaption")
                .children(children)),
            "graphic" => {
                let mut n = Node::new(node::IMAGE).children(children);
                if let Some(url) = url {
                    n = n.prop(prop::URL, url.to_string());
                }
                if let Some(width) = get_attr(attrs, "width") {
                    n = n.prop("tei:width", width.to_string());
                }
                if let Some(height) = get_attr(attrs, "height") {
                    n = n.prop("tei:height", height.to_string());
                }
                Ok(n)
            }

            // Tables
            "table" => Ok(Node::new(node::TABLE).children(children)),
            "row" => Ok(Node::new(node::TABLE_ROW).children(children)),
            "cell" => {
                let is_header = matches!(rend, Some("header" | "label"))
                    || get_attr(attrs, "role") == Some("label");
                let mut n = if is_header {
                    Node::new(node::TABLE_HEADER).children(children)
                } else {
                    Node::new(node::TABLE_CELL).children(children)
                };
                if let Some(cols) = get_attr(attrs, "cols") {
                    n = n.prop("tei:cols", cols.to_string());
                }
                if let Some(rows) = get_attr(attrs, "rows") {
                    n = n.prop("tei:rows", rows.to_string());
                }
                Ok(n)
            }

            // Notes/footnotes
            "note" => {
                let mut n = Node::new(node::FOOTNOTE_DEF).children(children);
                if let Some(place) = get_attr(attrs, "place") {
                    n = n.prop("tei:place", place.to_string());
                }
                if let Some(t) = type_attr {
                    n = n.prop("tei:type", t.to_string());
                }
                Ok(n)
            }

            // Formula: display by default; `type="inline"` marks an inline
            // formula embedded in running text.
            "formula" => {
                let text = extract_text(&children);
                if type_attr == Some("inline") {
                    Ok(Node::new("math_inline").prop("math:source", text))
                } else {
                    Ok(Node::new("math_display").prop("math:source", text))
                }
            }

            // Line/page breaks
            "lb" => Ok(Node::new(node::LINE_BREAK)),
            "pb" => Ok(Node::new(node::HORIZONTAL_RULE)),

            // Whether an element without a mapping becomes a `div` or a `span` decides whether the
            // writer puts it in a paragraph.
            _ => {
                if is_block_element(name) {
                    Ok(generic_div(name, children))
                } else {
                    Ok(generic_span(name, children))
                }
            }
        };

        node.map(|n| attach_attrs(name, n, attrs))
    }

    /// Whether `name` is a TEI bibliographic reference container — its children
    /// are citation sub-fields, not ordinary document content, so
    /// `convert_children` dispatches them through [`convert_biblio_field`]
    /// instead of [`convert_element`]. `<biblStruct>` always counts (it has no
    /// other use in TEI); `<bibl>` only counts when it is a direct child of
    /// `<listBibl>` — see the `"bibl"` arm of [`convert_element`], which this
    /// must agree with exactly, for why a bare `<bibl>` elsewhere is left as a
    /// lightweight inline citation instead.
    fn is_biblio_container(name: &str, parent_name: &str) -> bool {
        name == "biblStruct" || (name == "bibl" && parent_name == "listBibl")
    }

    /// Whether `name`, encountered *while already inside* biblio scope, is a
    /// structural pass-through wrapper whose own children remain citation
    /// sub-fields (as opposed to a leaf field like `<author>`/`<title>`, whose
    /// children are ordinary inline content — see `convert_children`'s
    /// `child_in_biblio` computation for why this distinction matters).
    ///
    /// `<analytic>` groups the fields describing the citation's own entity (an
    /// article's title/authors); `<imprint>` groups the publication facts
    /// (`<publisher>`/`<pubPlace>`/`<date>`) inside a `<monogr>`. Both are
    /// presentational groupings of *this* entry's own fields, so their children
    /// splice straight into the entry (see `convert_biblio_field`'s
    /// `"analytic" | "imprint"` arm) rather than becoming a nested entity.
    ///
    /// `<monogr>`/`<series>` are different: they describe the *containing*
    /// publication (the journal/book an article appeared in, or the series a
    /// book belongs to) as its own citable unit — modeled as a nested
    /// `bibliography_entry` (see `convert_biblio_field`'s `"monogr" | "series"`
    /// arm), mirroring DocBook's `<biblioset>` nesting. The analytic level's
    /// fields flatten into the entry's direct children, while monogr/series
    /// become nested `bibliography_entry` children.
    fn is_biblio_field_wrapper(name: &str) -> bool {
        matches!(name, "analytic" | "monogr" | "series" | "imprint")
    }

    /// Convert one child of a bibliographic reference container (see
    /// [`is_biblio_container`]/[`is_biblio_field_wrapper`]) into zero or more IR
    /// nodes.
    ///
    /// `children` are `name`'s own children, already recursively converted
    /// (inheriting the same biblio-field dispatch — see `convert_children`'s
    /// `in_biblio` threading).
    fn convert_biblio_field(name: &str, attrs: &Attrs, children: Vec<Node>) -> Vec<Node> {
        let fields = match name {
            // Transparent structural wrappers: splice their own
            // (already-converted) children straight into the entry as siblings
            // rather than nesting one level deeper — see `is_biblio_field_wrapper`.
            "analytic" | "imprint" => return children,

            // The containing publication (journal/book/series), modeled as its
            // own nested `bibliography_entry` — see `is_biblio_field_wrapper`.
            "monogr" | "series" => vec![build_bibliography_entry(name, attrs, children)],

            "author" => vec![bib_field("author", "author", children, None)],
            "editor" => vec![bib_field("editor", "editor", children, None)],

            // `<title>`'s `@level` (`a`/`m`/`s`/`u`) names which bibliographic
            // level it describes, but the analytic/monogr/series structural
            // nesting already tells the writer which level a title
            // belongs to positionally — `@level` is preserved verbatim as
            // `tei:attr:level` purely so an unusual original value (or a
            // `<title>` with no clear structural home) round-trips exactly,
            // without the writer needing to guess it back from context alone.
            "title" => {
                let mut node = bib_field("title", "title", children, None);
                if let Some(level) = get_attr(attrs, "level") {
                    node = node.prop("tei:attr:level", level.to_string());
                }
                vec![node]
            }

            "publisher" => vec![bib_field("publisher", "publisher", children, None)],
            "pubPlace" => vec![bib_field("publisher_location", "pubPlace", children, None)],
            "edition" => vec![bib_field("edition", "edition", children, None)],

            // `@unit` names what `<biblScope>` measures: `volume`/`vol` and
            // `issue`/`number` map directly onto the standard roles; a
            // `page`/`pp` scope with explicit `@from`/`@to` bounds splits
            // unambiguously into `page_first`/`page_last` (each a plain-text
            // field, since a page number carries no markup); anything else
            // (an unbounded page range as free text, or any other unit value)
            // is kept as a `misc` field with the original `@unit` preserved
            // raw, rather than guessing at a split.
            "biblScope" => convert_bibl_scope(attrs, children),

            // `@type` (`doi`/`isbn`/`issn`/`url`/... plus an open vocabulary)
            // names the identifier scheme.
            "idno" => vec![bib_field(
                "identifier",
                "idno",
                children,
                get_attr(attrs, "type"),
            )],

            // `att.datable`'s dating attributes (`@when`/`@notBefore`/
            // `@notAfter`/`@from`/`@to`, or their `-iso`-suffixed siblings) —
            // see `date_marker`/`resolve_tei_date` for how these become the
            // structured `prop::DATE` (or are demoted to a raw-preserved `misc`
            // field when they can't be).
            "date" => vec![date_marker(attrs, children)],

            // Every other citation-scope element this reader has no dedicated
            // mapping for (`respStmt`, `extent`, `note`, `textLang`,
            // `availability`, `distributor`, `authority`, `ptr`/`ref` used as a
            // citation link, ...): raw-preserve as a `misc` field tagged with
            // the original element name (its own children stay ordinary
            // markup-capable inline nodes), rather than silently dropping it.
            _ => vec![bib_field("misc", name, children, None)],
        };
        fields
            .into_iter()
            .map(|field| {
                if field.kind.as_str() == node::BIBLIOGRAPHY_FIELD {
                    attach_attrs(name, field, attrs)
                } else {
                    field
                }
            })
            .collect()
    }

    /// Convert a `<biblScope>` element into one or more `bibliography_field`
    /// nodes — see `convert_biblio_field`'s `"biblScope"` arm for the role
    /// mapping this implements.
    fn convert_bibl_scope(attrs: &Attrs, children: Vec<Node>) -> Vec<Node> {
        let unit = get_attr(attrs, "unit");
        if let Some(unit_str @ ("page" | "pp")) = unit
            && let (Some(from), Some(to)) = (get_attr(attrs, "from"), get_attr(attrs, "to"))
        {
            let page_field = |role: &str, text: &str| {
                Node::new(node::BIBLIOGRAPHY_FIELD)
                    .prop(prop::FIELD_ROLE, role.to_string())
                    .prop("tei:tag", "biblScope")
                    .prop("tei:attr:unit", unit_str.to_string())
                    .child(Node::new(node::TEXT).prop(prop::CONTENT, text.to_string()))
            };
            return vec![page_field("page_first", from), page_field("page_last", to)];
        }
        let role = match unit {
            Some("volume") | Some("vol") => "volume",
            Some("issue") | Some("number") => "issue",
            _ => "misc",
        };
        let mut node = bib_field(role, "biblScope", children, None);
        if let Some(u) = unit {
            node = node.prop("tei:attr:unit", u.to_string());
        }
        vec![node]
    }

    /// Build one `bibliography_field` node: `role` is the standard
    /// `prop::FIELD_ROLE` value; `tag` is the original TEI element name
    /// (round-tripped via `tei:tag` so the writer can restore the
    /// exact source element); `scheme`, if given, becomes `prop::FIELD_SCHEME`
    /// (used only by `<idno>`'s `@type`).
    fn bib_field(role: &str, tag: &str, children: Vec<Node>, scheme: Option<&str>) -> Node {
        let mut node = Node::new(node::BIBLIOGRAPHY_FIELD)
            .prop(prop::FIELD_ROLE, role.to_string())
            .prop("tei:tag", tag.to_string())
            .children(children);
        if let Some(scheme) = scheme {
            node = node.prop(prop::FIELD_SCHEME, scheme.to_string());
        }
        node
    }

    /// The five TEI `att.datable` dating-value attribute names this reader
    /// understands. `when` marks a single point in time; `notBefore`/
    /// `notAfter`/`from`/`to` each mark a one-sided *bound*, not a point. See
    /// [`resolve_tei_date`] for how each is resolved.
    const DATE_ATTRS: [&str; 5] = ["when", "notBefore", "notAfter", "from", "to"];

    /// Look up a TEI dating attribute's effective value: the `-iso`-suffixed
    /// sibling (e.g. `when-iso`) is preferred when present, per the TEI
    /// Guidelines' `att.datable.iso` class — it supplies an ISO-normalized value
    /// alongside a base attribute that may use a non-ISO dating scheme.
    fn tei_date_value<'a>(attrs: &'a Attrs, name: &str) -> Option<&'a str> {
        get_attr(attrs, &format!("{name}-iso")).or_else(|| get_attr(attrs, name))
    }

    /// Resolve a `<date>` element's structured date from its `att.datable`
    /// attributes. Returns `(map, attr_name)` when exactly one dating attribute
    /// resolves unambiguously — `attr_name` is the base attribute name used
    /// (`when`/`notBefore`/`notAfter`/`from`/`to`, without the `-iso` suffix
    /// even if the `-iso` sibling supplied the actual value), recorded by the
    /// caller as `tei:date-attr` so a reader can tell a point-in-time (`when`)
    /// apart from a one-sided bound (the other four) without that distinction
    /// being lost by flattening both into the same bare Map.
    ///
    /// Returns `None` when *both* `notBefore`+`notAfter` or *both* `from`+`to`
    /// are present together. Those pairs jointly express a genuine two-point
    /// RANGE (a lower bound and an upper bound), which does not fit
    /// `prop::DATE`'s single year/month/day Map at all — there is no single
    /// "the" point to store, unlike a lone `notBefore` or `notAfter` (which is
    /// adequately captured as one bound, tagged via `tei:date-attr`). The caller falls back to raw-preserving the
    /// original attributes on a `misc` field instead of populating `prop::DATE`
    /// for this case.
    fn resolve_tei_date(attrs: &Attrs) -> Option<(HashMap<String, PropValue>, &'static str)> {
        let has = |n: &str| {
            get_attr(attrs, n).is_some() || get_attr(attrs, &format!("{n}-iso")).is_some()
        };
        let range_pair = (has("notBefore") && has("notAfter")) || (has("from") && has("to"));
        if range_pair {
            return None;
        }
        for name in DATE_ATTRS {
            if let Some(v) = tei_date_value(attrs, name)
                && let Some(map) = parse_tei_date_string(v)
            {
                return Some((map, name));
            }
        }
        None
    }

    /// Parse a dating attribute's unambiguous forms (`YYYY`, `YYYY-MM`,
    /// `YYYY-MM-DD`, optionally followed by a `T`-separated time component,
    /// which is ignored — `prop::DATE` has no time-of-day slot) into
    /// `prop::DATE`'s map. Returns `None` for anything else (TEI does not
    /// constrain these attributes to a single format — e.g. a non-Gregorian
    /// calendar date with no `-iso` sibling) rather than guess.
    fn parse_tei_date_string(text: &str) -> Option<HashMap<String, PropValue>> {
        let date_part = text.split('T').next().unwrap_or(text).trim();
        let parts: Vec<&str> = date_part.split('-').collect();
        match parts.as_slice() {
            [y] => Some(date_map(parse_year_text(y)?, None, None)),
            [y, m] => Some(date_map(
                parse_year_text(y)?,
                Some(parse_two_digit(m, 1..=12)?),
                None,
            )),
            [y, m, d] => Some(date_map(
                parse_year_text(y)?,
                Some(parse_two_digit(m, 1..=12)?),
                Some(parse_two_digit(d, 1..=31)?),
            )),
            _ => None,
        }
    }

    fn date_map(year: i64, month: Option<i64>, day: Option<i64>) -> HashMap<String, PropValue> {
        let mut map = HashMap::new();
        map.insert("year".to_string(), PropValue::Int(year));
        if let Some(month) = month {
            map.insert("month".to_string(), PropValue::Int(month));
        }
        if let Some(day) = day {
            map.insert("day".to_string(), PropValue::Int(day));
        }
        map
    }

    fn parse_year_text(text: &str) -> Option<i64> {
        let t = text.trim();
        if t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    }

    fn parse_two_digit(text: &str, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
        if text.len() == 2 && text.chars().all(|c| c.is_ascii_digit()) {
            text.parse::<i64>().ok().filter(|n| range.contains(n))
        } else {
            None
        }
    }

    /// Build an internal `tei:_date` marker node for a `<date>` element (see
    /// `convert_biblio_field`'s `"date"` arm) — consumed and removed by
    /// `build_bibliography_entry`, never a real IR node kind that could leak
    /// into the final tree. Carries the resolved `prop::DATE` Map + `tei:date-
    /// attr` when `resolve_tei_date` succeeds, and *always* raw-preserves every
    /// dating attribute present (`tei:attr:{name}`) — needed both for the
    /// misc-field fallback (unresolved/range case) and so a second date on the
    /// same entry level (see `build_bibliography_entry`) isn't lost even when a
    /// first one was already promoted to `prop::DATE`. `children` (the date's
    /// own already-converted markup-capable content, e.g. `<date>1 May
    /// <num value="2020">2020</num></date>`) is kept on the marker so its
    /// display text can be recovered as `tei:date-text` even when the date
    /// resolves via an attribute.
    fn date_marker(attrs: &Attrs, children: Vec<Node>) -> Node {
        let mut marker = Node::new("tei:_date").children(children);
        if let Some((map, attr_name)) = resolve_tei_date(attrs) {
            marker = marker.prop(prop::DATE, PropValue::Map(map));
            marker = marker.prop("tei:date-attr", attr_name.to_string());
        }
        for (name, value) in attrs {
            marker = marker.prop(format!("tei:attr:{name}"), value.as_str());
            if value.has_entity_refs() {
                marker = marker.prop(format!("tei:attr-parts:{name}"), attr_prop(value));
            }
        }
        marker
    }

    /// Build a `bibliography_entry` node for a `<biblStruct>`/`<bibl>`/
    /// `<monogr>`/`<series>` element. `tag` is the original element name
    /// (round-tripped via `tei:tag` so the writer knows which wrapper
    /// to re-emit, and whether `<analytic>`/`<imprint>` wrapping applies).
    /// `children` are the already-converted `bibliography_field`/nested-entry/
    /// date-marker siblings (see `convert_biblio_field`); this function pulls
    /// the internal `tei:_date` marker(s) back out. The *first* marker with a
    /// resolved date is promoted onto the entry as `prop::DATE` (+ `tei:date-
    /// attr`, + `tei:date-text` if the source `<date>` had its own display
    /// text); every other marker on this same level (an unresolved/range date,
    /// or a second date alongside the primary one — TEI permits e.g. both a
    /// publication date and a copyright date) is demoted to an ordinary `misc`
    /// field instead of being lost, preserving whichever raw `tei:attr:*`
    /// attributes it carried.
    fn build_bibliography_entry(tag: &str, attrs: &Attrs, children: Vec<Node>) -> Node {
        let mut date_markers = Vec::new();
        let mut kids = Vec::with_capacity(children.len());
        for child in children {
            if child.kind.as_str() == "tei:_date" {
                date_markers.push(child);
            } else {
                kids.push(child);
            }
        }
        let mut entry = Node::new(node::BIBLIOGRAPHY_ENTRY).prop("tei:tag", tag.to_string());
        let mut promoted = false;
        for marker in date_markers {
            if !promoted && let Some(PropValue::Map(map)) = marker.props.get(prop::DATE) {
                entry = entry.prop(prop::DATE, PropValue::Map(map.clone()));
                if let Some(attr_name) = marker.props.get_str("tei:date-attr") {
                    entry = entry.prop("tei:date-attr", attr_name.to_string());
                }
                let text = extract_text(&marker.children);
                if !text.is_empty() {
                    entry = entry.prop("tei:date-text", text);
                }
                promoted = true;
                continue;
            }
            let mut field = Node::new(node::BIBLIOGRAPHY_FIELD)
                .prop(prop::FIELD_ROLE, "misc")
                .prop("tei:tag", "date")
                .children(marker.children);
            for (key, value) in marker.props.iter() {
                if key.starts_with("tei:attr:") || key.starts_with("tei:attr-parts:") {
                    field = field.prop(key.clone(), value.clone());
                }
            }
            kids.push(field);
        }
        attach_attrs(tag, entry.children(kids), attrs)
    }

    /// Turn the converted content of a `<teiHeader>` into metadata fields. Its wrapper elements
    /// have been unwrapped by then, so all fields are in `nodes`.
    ///
    /// An element without a field of its own, such as `<msDesc>`, gives two: its text by its name,
    /// and its XML by its name with `_raw`. The whole header is kept besides, so nothing here has
    /// to be complete.
    fn extract_metadata(nodes: &[Node], metadata: &mut Properties) {
        let mut fields: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut add = |key: &str, value: &str| {
            let value = value.trim();
            if !value.is_empty() {
                fields.entry(key.into()).or_default().push(value.into());
            }
        };
        for node in nodes {
            let text = extract_text(&node.children);
            if node.kind.as_str() == node::HEADING {
                match node.props.get_str("tei:attr:type") {
                    Some("sub") => add("subtitle", &text),
                    _ => add("title", &text),
                }
                continue;
            }
            let Some(tag) = node.props.get_str("tei:tag") else {
                continue;
            };
            match tag {
                "author" | "editor" | "publisher" | "idno" | "abstract" => add(tag, &text),
                "language" => add(tag, node.props.get_str("tei:ident").unwrap_or(&text)),
                "keywords" => {
                    let terms = collect_terms(&node.children);
                    if terms.is_empty() {
                        add(tag, &text);
                    }
                    for term in terms {
                        add(tag, &term);
                    }
                }
                "change" if !text.trim().is_empty() => {
                    let text = text.trim();
                    match node.props.get_str("tei:when") {
                        Some(when) => add("revisions", &format!("{when}: {text}")),
                        None => add("revisions", text),
                    }
                }
                _ => {
                    if let Some(raw) = node.props.get_str("tei:raw") {
                        add(tag, &text);
                        add(&format!("{tag}_raw"), raw);
                    }
                }
            }
        }
        for (key, mut values) in fields {
            let separator = match &*key {
                "keywords" => ", ",
                _ if key.ends_with("_raw") => "",
                _ => "; ",
            };
            if let Some(earlier) = metadata.get_str(&key) {
                values.insert(0, earlier.to_string());
            }
            // The separator may occur in a value.
            if !separator.is_empty() && (values.len() > 1 || values[0].contains(separator)) {
                let list = values.iter().cloned().map(PropValue::String).collect();
                metadata.set(format!("tei:values:{key}"), PropValue::List(list));
            }
            metadata.set(key, values.join(separator));
        }
    }

    /// Collect the text of every `definition_term` descendant (used for
    /// `<keywords><term>…</term>…</keywords>`).
    fn collect_terms(nodes: &[Node]) -> Vec<String> {
        let mut out = Vec::new();
        for node in nodes {
            if node.kind.as_str() == node::DEFINITION_TERM {
                let text = extract_text(&node.children);
                if !text.is_empty() {
                    out.push(text);
                }
            }
            out.extend(collect_terms(&node.children));
        }
        out
    }

    fn extract_text(nodes: &[Node]) -> String {
        let mut text = String::new();
        for node in nodes {
            // Other raw nodes hold comments and processing instructions.
            if (node.kind.as_str() == node::TEXT || node.props.contains("tei:entity"))
                && let Some(content) = node.props.get_str(prop::CONTENT)
            {
                text.push_str(content);
            }
            text.push_str(&extract_text(&node.children));
        }
        text
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn test_parse_simple_document() {
            let tei = r#"<?xml version="1.0"?>
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt>
        <title>Test Document</title>
      </titleStmt>
    </fileDesc>
  </teiHeader>
  <text>
    <body>
      <p>Hello, world!</p>
    </body>
  </text>
</TEI>"#;

            let result = parse(tei).unwrap();
            let doc = result.value;
            assert!(!doc.content.children.is_empty());
            assert_eq!(doc.metadata.get_str("title"), Some("Test Document"));
        }

        #[test]
        fn test_parse_divisions() {
            let tei = r#"<?xml version="1.0"?>
<TEI>
  <text>
    <body>
      <div>
        <head>Introduction</head>
        <p>Content here.</p>
      </div>
    </body>
  </text>
</TEI>"#;

            let result = parse(tei).unwrap();
            let doc = result.value;
            assert!(!doc.content.children.is_empty());
        }

        #[test]
        fn test_parse_lists() {
            let tei = r#"<?xml version="1.0"?>
<TEI>
  <text>
    <body>
      <list>
        <item>Item 1</item>
        <item>Item 2</item>
      </list>
    </body>
  </text>
</TEI>"#;

            let result = parse(tei).unwrap();
            let doc = result.value;
            assert!(!doc.content.children.is_empty());
        }

        #[test]
        fn test_parse_formatting() {
            let tei = r#"<?xml version="1.0"?>
<TEI>
  <text>
    <body>
      <p><hi rend="italic">italic</hi> and <hi rend="bold">bold</hi> text</p>
    </body>
  </text>
</TEI>"#;

            let result = parse(tei).unwrap();
            let doc = result.value;
            assert!(!doc.content.children.is_empty());
        }

        #[test]
        fn test_parse_table() {
            let tei = r#"<?xml version="1.0"?>
<TEI>
  <text>
    <body>
      <table>
        <row>
          <cell rend="header">Header</cell>
        </row>
        <row>
          <cell>Cell</cell>
        </row>
      </table>
    </body>
  </text>
</TEI>"#;

            let result = parse(tei).unwrap();
            let doc = result.value;
            assert!(!doc.content.children.is_empty());
        }

        #[test]
        fn test_xml_id_and_n_preserved() {
            let tei =
                r#"<TEI><text><body><div xml:id="d1" n="1"><p>Text</p></div></body></text></TEI>"#;
            let result = parse(tei).unwrap();
            let doc = result.value;
            let div = doc
                .content
                .children
                .iter()
                .find(|n| n.kind.as_str() == node::DIV)
                .expect("div node");
            assert_eq!(div.props.get_str(prop::ID), Some("d1"));
            assert_eq!(div.props.get_str("tei:n"), Some("1"));
        }

        #[test]
        fn test_unresolvable_entity_preserved() {
            let tei = r#"<TEI><text><body><p>a &custom; b</p></body></text></TEI>"#;
            let result = parse(tei).unwrap();
            let doc = result.value;
            let para = doc
                .content
                .children
                .iter()
                .find(|n| n.kind.as_str() == node::PARAGRAPH)
                .expect("paragraph node");
            assert!(
                para.children
                    .iter()
                    .any(|n| n.kind.as_str() == node::RAW_INLINE)
            );
        }
    }
}

#[cfg(all(feature = "writer-builder", feature = "rescribe"))]
pub mod write {
    use std::collections::HashMap;

    use crate::chars::{is_char, is_name};
    use crate::{AttrValue, Node as TNode, Span as TSpan, TeiDoc, XmlDecl};

    use rescribe_core::{
        ConversionResult, Document, EmitError, FidelityWarning, Node, PropValue, Severity,
        WarningKind,
    };
    use rescribe_format_api::Emit as _;
    use rescribe_std::{node, prop};

    /// Emit a document to TEI XML.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut w = Warnings {
            list: Vec::new(),
            head_level: DEFAULT_HEAD_LEVEL,
        };
        warn_lost_metadata(doc, &mut w);
        for id in doc.resources.keys() {
            w.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::FeatureLost("resource".to_string()),
                format!("dropped the embedded resource {id:?}"),
            ));
        }

        let mut parts: Vec<TNode> = header(doc, &mut w).into_iter().collect();

        let nodes = &doc.content.children;
        let is_part = |node: &Node, part| node.props.get_str("tei:part") == Some(part);
        let front = nodes.iter().take_while(|n| is_part(n, "front")).count();
        let (front, rest) = nodes.split_at(front);
        let back = rest.iter().rev().take_while(|n| is_part(n, "back")).count();
        let (body, back) = rest.split_at(rest.len() - back);
        let mut text = Vec::new();
        for (name, nodes) in [("front", front), ("body", body), ("back", back)] {
            if name == "body" || !nodes.is_empty() {
                let content = blocks(nodes, &mut w);
                text.push(outer_element(name, content, doc));
            }
        }
        parts.push(outer_element("text", text, doc));

        let raw = |key| doc.metadata.get_str(key).map(tei_raw);
        // It declares the entities that raw XML may refer to.
        let doctype = doc
            .metadata
            .get_str("tei:doctype")
            .map(|content| TNode::Doctype {
                content: content.to_string(),
                span: TSpan::NONE,
            });
        let mut nodes: Vec<TNode> = raw("tei:prolog").into_iter().chain(doctype).collect();
        nodes.push(outer_element("TEI", parts, doc));
        nodes.extend(raw("tei:epilog"));
        if replace_invalid(&mut nodes) {
            w.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::FeatureLost("invalid-xml".to_string()),
                "replaced characters that XML forbids, or forbids in a name",
            ));
        }

        let doc = TeiDoc {
            xml_decl: Some(XmlDecl {
                version: "1.0".to_string(),
                encoding: Some("UTF-8".to_string()),
                standalone: None,
                span: TSpan::NONE,
            }),
            nodes,
        };
        Ok(ConversionResult::with_warnings(doc.emit(), w.list))
    }

    /// `<TEI>`, or an element that structures it, with the attributes the reader kept in the
    /// metadata.
    fn outer_element(name: &str, children: Vec<TNode>, doc: &Document) -> TNode {
        let prefix = format!("tei:{name}/@");
        let mut attrs: Vec<(String, AttrValue<'static>)> = doc
            .metadata
            .iter()
            .filter_map(|(key, value)| {
                Some((key.strip_prefix(&prefix)?.to_string(), attr_value(value)?))
            })
            .collect();
        // `Properties` iterates in no particular order.
        attrs.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        if name == "TEI" && attrs.iter().all(|(name, _)| name != "xmlns") {
            let namespace = "http://www.tei-c.org/ns/1.0";
            attrs.insert(0, ("xmlns".to_string(), namespace.into()));
        }
        TNode::Element {
            name: name.to_string(),
            attrs,
            self_closing: children.is_empty(),
            children,
            span: TSpan::NONE,
        }
    }

    /// Undo the reader's `attr_prop`.
    fn attr_value(prop: &PropValue) -> Option<AttrValue<'static>> {
        let parts = match prop {
            PropValue::String(value) => return Some(value.clone().into()),
            PropValue::List(parts) => parts,
            _ => return None,
        };
        let string = |prop: Option<&PropValue>| match prop {
            Some(PropValue::String(text)) => Some(text.clone()),
            _ => None,
        };
        let mut value = AttrValue::default();
        for part in parts {
            match part {
                PropValue::Map(map) => value.push_entity_ref(
                    &string(map.get("entity"))?,
                    string(map.get("text")).as_deref(),
                ),
                text => value.push_str(&string(Some(text))?),
            }
        }
        Some(value)
    }

    /// Put back the entity references in the attributes of the element written for `node`, where
    /// the attribute still has the value it was read with.
    fn restore_entity_refs(node: &Node, written: &mut [TNode]) {
        let Some(TNode::Element { attrs, .. }) = written.first_mut() else {
            return;
        };
        for (name, value) in attrs {
            if let Some(parts) = node.props.get(&format!("tei:attr-parts:{name}"))
                && let Some(original) = attr_value(parts)
                && original.as_str() == value.as_str()
            {
                *value = original;
            }
        }
    }

    /// Put U+FFFD for characters that can't be in XML. Whether there was one, or an invalid name,
    /// which [`TeiDoc::emit`] replaces.
    fn replace_invalid(nodes: &mut [TNode]) -> bool {
        let mut found = false;
        let mut pending: Vec<&mut TNode> = nodes.iter_mut().collect();
        let clean = |text: &str| {
            text.contains(|c| !is_char(c))
                .then(|| text.replace(|c| !is_char(c), "\u{FFFD}"))
        };
        while let Some(node) = pending.pop() {
            match node {
                TNode::Text { content, .. } => {
                    if let Some(cleaned) = clean(content) {
                        *content = cleaned;
                        found = true;
                    }
                }
                TNode::Element {
                    name,
                    attrs,
                    children,
                    ..
                } => {
                    found |= !is_name(name) || attrs.iter().any(|(name, _)| !is_name(name));
                    for (_, value) in attrs {
                        if let Some(cleaned) = clean(value.as_str()) {
                            *value = cleaned.into();
                            found = true;
                        }
                    }
                    pending.extend(children);
                }
                _ => {}
            }
        }
        found
    }

    // ── The header ──────────────────────────────────────────────────────────

    /// The metadata fields that the header has an element for. The reader makes the same ones.
    const HEADER_FIELDS: [&str; 10] = [
        "title",
        "subtitle",
        "author",
        "editor",
        "publisher",
        "idno",
        "language",
        "abstract",
        "keywords",
        "revisions",
    ];

    fn warn_lost_metadata(doc: &Document, w: &mut Warnings) {
        for (key, value) in doc.metadata.iter() {
            let is_written = key.starts_with("tei:")
                || doc.metadata.contains(&format!("{key}_raw"))
                || matches!(value, PropValue::String(_))
                    && (HEADER_FIELDS.contains(&key.as_str()) || key.ends_with("_raw"));
            if !is_written {
                w.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("the metadata field `{key}` isn't written to the header"),
                ));
            }
        }
    }

    /// The `<teiHeader>`: the one that was read, if the metadata still says the same, or one made
    /// from the metadata.
    fn header(doc: &Document, w: &mut Warnings) -> Option<TNode> {
        if let Some(original) = doc.metadata.get_str("tei:header") {
            let doctype = doc.metadata.get_str("tei:doctype");
            let read = super::read::header_metadata(original, doctype);
            let is_same = read
                .iter()
                .filter(|(key, _)| !key.starts_with("tei:"))
                .all(|(key, value)| doc.metadata.get(key) == Some(value))
                && doc.metadata.iter().all(|(key, _)| {
                    read.contains(key)
                        || !HEADER_FIELDS.contains(&key.as_str()) && !key.ends_with("_raw")
                });
            if is_same {
                return Some(tei_raw(original));
            }
            w.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::Simplified("tei:teiHeader".to_string()),
                "the metadata was changed, so the header is made anew from its fields; what it \
                 had besides is lost",
            ));
        }
        generated_header(doc)
    }

    /// The values of a metadata field that can have several, separated by `separator`.
    fn values(doc: &Document, key: &str, separator: Option<&str>) -> Vec<String> {
        let Some(joined) = doc.metadata.get_str(key) else {
            return Vec::new();
        };
        if let Some(PropValue::List(list)) = doc.metadata.get(&format!("tei:values:{key}")) {
            let list: Vec<&str> = list
                .iter()
                .filter_map(|value| match value {
                    PropValue::String(value) => Some(value.as_str()),
                    _ => None,
                })
                .collect();
            let is_current = if key == "keywords" { ", " } else { "; " };
            if list.join(is_current) == joined {
                return list.into_iter().map(str::to_string).collect();
            }
        }
        match separator {
            Some(separator) => joined.split(separator).map(str::to_string).collect(),
            None => vec![joined.to_string()],
        }
    }

    /// Where in the header an element that the reader kept as XML belongs.
    fn header_parent(name: &str) -> &'static str {
        match name {
            "sponsor" | "funder" | "principal" | "respStmt" | "meeting" => "titleStmt",
            "editionStmt" => "editionStmt",
            "extent" => "extent",
            "distributor" | "authority" | "pubPlace" | "address" | "date" | "availability"
            | "ptr" | "ref" => "publicationStmt",
            "seriesStmt" => "seriesStmt",
            "notesStmt" => "notesStmt",
            "msDesc" | "bibl" | "biblStruct" | "biblFull" | "listBibl" | "recordingStmt"
            | "scriptStmt" | "listPerson" | "listPlace" | "listOrg" | "listEvent" => "sourceDesc",
            "catRef" | "classCode" => "textClass",
            "encodingDesc" | "xenoData" => "teiHeader",
            "listChange" => "revisionDesc",
            _ => "profileDesc",
        }
    }

    fn generated_header(doc: &Document) -> Option<TNode> {
        let element = |name: &str, text: &str| tei_element(name, vec![], vec![tei_text(text)]);
        let mut raw: Vec<(&str, &str)> = doc
            .metadata
            .iter()
            .filter_map(|(key, _)| Some((key.strip_suffix("_raw")?, doc.metadata.get_str(key)?)))
            .collect();
        // `Properties` iterates in no particular order.
        raw.sort_unstable();
        let has_field = |key: &&str| doc.metadata.get_str(key).is_some();
        if raw.is_empty() && !HEADER_FIELDS.iter().any(has_field) {
            return None;
        }
        let kept = |parent: &str| -> Vec<TNode> {
            let parts = raw.iter().filter(|(name, _)| header_parent(name) == parent);
            parts.map(|(_, xml)| tei_raw(xml)).collect()
        };
        let several = |key: &str, separator, name: &str| -> Vec<TNode> {
            let values = values(doc, key, separator);
            values.iter().map(|value| element(name, value)).collect()
        };
        let wrapped = |name: &str, content: Vec<TNode>| {
            (!content.is_empty()).then(|| tei_element(name, vec![], content))
        };

        let mut titles = several("title", None, "title");
        if titles.is_empty() {
            titles.push(element("title", "Untitled"));
        }
        for subtitle in values(doc, "subtitle", None) {
            let attrs = vec![("type".to_string(), "sub".to_string())];
            titles.push(tei_element("title", attrs, vec![tei_text(subtitle)]));
        }
        titles.extend(several("author", Some("; "), "author"));
        titles.extend(several("editor", Some("; "), "editor"));
        titles.extend(kept("titleStmt"));

        let mut publication = several("publisher", None, "publisher");
        publication.extend(several("idno", None, "idno"));
        publication.extend(kept("publicationStmt"));
        if publication.is_empty() {
            publication.push(element("p", "Generated by rescribe"));
        }
        let mut source = kept("sourceDesc");
        if source.is_empty() {
            source.push(element("p", "Converted document"));
        }
        let mut file = vec![tei_element("titleStmt", vec![], titles)];
        file.extend(kept("editionStmt"));
        file.extend(kept("extent"));
        file.push(tei_element("publicationStmt", vec![], publication));
        file.extend(kept("seriesStmt"));
        file.extend(kept("notesStmt"));
        file.push(tei_element("sourceDesc", vec![], source));

        let languages = values(doc, "language", Some("; "));
        let languages = languages.into_iter().map(|language| {
            let attrs = vec![("ident".to_string(), language)];
            tei_element("language", attrs, vec![])
        });
        let mut profile: Vec<TNode> = wrapped("langUsage", languages.collect())
            .into_iter()
            .collect();
        profile.extend(several("abstract", None, "abstract"));
        let terms = several("keywords", Some(", "), "term");
        let mut classes: Vec<TNode> = wrapped("keywords", terms).into_iter().collect();
        classes.extend(kept("textClass"));
        profile.extend(wrapped("textClass", classes));
        profile.extend(kept("profileDesc"));

        let mut changes: Vec<TNode> = values(doc, "revisions", Some("; "))
            .iter()
            .map(|entry| match entry.split_once(": ") {
                Some((when, text)) if is_date(when) => {
                    let attrs = vec![("when".to_string(), when.to_string())];
                    tei_element("change", attrs, vec![tei_text(text)])
                }
                _ => element("change", entry),
            })
            .collect();
        changes.extend(kept("revisionDesc"));

        let mut content = vec![tei_element("fileDesc", vec![], file)];
        content.extend(kept("teiHeader"));
        content.extend(wrapped("profileDesc", profile));
        content.extend(wrapped("revisionDesc", changes));
        Some(tei_element("teiHeader", vec![], content))
    }

    /// Whether `text` could be the value of a `when` attribute.
    fn is_date(text: &str) -> bool {
        text.contains(|c: char| c.is_ascii_digit())
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'T' | b'Z' | b'+' | b'.'))
    }

    /// An element; of attributes given more than once, the last value counts.
    fn tei_element(name: &str, attrs: Vec<(String, String)>, children: Vec<TNode>) -> TNode {
        let mut index = HashMap::with_capacity(attrs.len());
        let mut unique: Vec<(String, String)> = Vec::with_capacity(attrs.len());
        for (name, value) in attrs {
            match index.get(&name) {
                Some(&i) => {
                    let (_, old): &mut (String, String) = &mut unique[i];
                    *old = value;
                }
                None => {
                    index.insert(name.clone(), unique.len());
                    unique.push((name, value));
                }
            }
        }
        TNode::Element {
            name: name.to_string(),
            attrs: unique
                .into_iter()
                .map(|(name, value)| (name, value.into()))
                .collect(),
            self_closing: children.is_empty(),
            children,
            span: TSpan::NONE,
        }
    }

    fn tei_raw(content: &str) -> TNode {
        TNode::Raw {
            content: content.to_string(),
            span: TSpan::NONE,
        }
    }

    // ── Sequences of nodes ──────────────────────────────────────────────────

    struct Warnings {
        list: Vec<FidelityWarning>,
        /// The level that the reader gives a `<head>` here.
        head_level: i64,
    }

    impl Warnings {
        fn push(&mut self, warning: FidelityWarning) {
            self.list.push(warning);
        }
    }

    /// The level of a `<head>` outside the divisions.
    const DEFAULT_HEAD_LEVEL: i64 = 2;

    /// The level of a `<head>` directly in the element written for `node`.
    fn head_level_in(node: &Node) -> i64 {
        if node.kind.as_str() != node::DIV || node.props.contains("tei:type") {
            return DEFAULT_HEAD_LEVEL;
        }
        match node.props.get_str("tei:tag") {
            None | Some("div1") => 1,
            Some("div3") => 3,
            Some("div4") => 4,
            Some("div5") => 5,
            Some("div6") => 6,
            Some(_) => DEFAULT_HEAD_LEVEL,
        }
    }

    /// Warn about the properties of `node` that TEI, or this translation, has nothing for.
    fn warn_lost_props(node: &Node, w: &mut Warnings) {
        for (key, _) in node.props.iter() {
            let is_written = key.starts_with("tei:")
                || key.starts_with("field:")
                || matches!(
                    key.as_str(),
                    // `alt` and `title` have warnings of their own.
                    prop::CONTENT
                        | prop::ID
                        | prop::LANGUAGE
                        | prop::URL
                        | prop::LABEL
                        | prop::FORMAT
                        | prop::ORDERED
                        | prop::LEVEL
                        | prop::DATE
                        | "math:source"
                        | "html:tag"
                )
                || key == prop::STYLE_ALIGN
                    && matches!(node.kind.as_str(), node::DIV | node::PARAGRAPH)
                || matches!(key.as_str(), prop::ALT | prop::TITLE)
                    && node.kind.as_str() == node::IMAGE;
            if !is_written {
                w.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.clone()),
                    format!("dropped the `{key}` of a `{}`", node.kind.as_str()),
                ));
            }
        }
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::EMPHASIS
                | node::STRONG
                | node::UNDERLINE
                | node::STRIKEOUT
                | node::SUBSCRIPT
                | node::SUPERSCRIPT
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
                | node::CODE
                | node::LINK
                | node::SPAN
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | "math_inline"
        )
    }

    /// Inline nodes for elements that TEI allows anywhere (`model.global`), paragraph or not.
    fn is_global(node: &Node) -> bool {
        node.kind.as_str() == node::LINE_BREAK
            || node.kind.as_str() == node::SPAN
                && matches!(
                    node.props.get_str("tei:tag"),
                    Some("gap" | "space" | "anchor" | "milestone")
                )
    }

    /// Content of an element that can hold text.
    fn mixed(nodes: &[Node], w: &mut Warnings) -> Vec<TNode> {
        nodes.iter().flat_map(|n| write_inline(n, w)).collect()
    }

    /// Content of an element that can't hold text: each run of inline nodes becomes a `<p>`.
    fn blocks(nodes: &[Node], w: &mut Warnings) -> Vec<TNode> {
        let mut out = Vec::new();
        let mut rest = nodes;
        while let Some(first) = rest.first() {
            if !is_inline(first) {
                out.extend(write_node(first, w));
                rest = &rest[1..];
                continue;
            }
            let len = rest
                .iter()
                .position(|n| !is_inline(n))
                .unwrap_or(rest.len());
            let (run, after) = rest.split_at(len);
            let content = mixed(run, w);
            if run.iter().all(is_global) {
                out.extend(content);
            } else {
                out.push(tei_element("p", vec![], content));
            }
            rest = after;
        }
        out
    }

    /// Write what is inside a node that has no counterpart in TEI.
    fn unsupported(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        w.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::UnsupportedNode(node.kind.as_str().to_string()),
            format!(
                "TEI has nothing for `{}`; kept its content",
                node.kind.as_str()
            ),
        ));
        let mut out: Vec<TNode> = node
            .props
            .get_str(prop::CONTENT)
            .map(tei_text)
            .into_iter()
            .collect();
        out.extend(mixed(&node.children, w));
        out
    }

    fn write_raw(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        let content = node.props.get_str(prop::CONTENT).unwrap_or("");
        match node.props.get_str(prop::FORMAT) {
            Some("tei") => vec![tei_raw(content)],
            format => {
                w.push(FidelityWarning::new(
                    Severity::Major,
                    WarningKind::FeatureLost("raw-content".to_string()),
                    format!(
                        "dropped raw content in format `{}`",
                        format.unwrap_or("unknown")
                    ),
                ));
                Vec::new()
            }
        }
    }

    /// The content of an element modeled as a string, or the markup it had in TEI.
    fn string_content(node: &Node, key: &str) -> Vec<TNode> {
        if let Some(raw) = node.props.get_str("tei:raw") {
            return vec![tei_raw(raw)];
        }
        node.props.get_str(key).map(tei_text).into_iter().collect()
    }

    fn tei_text(content: impl Into<String>) -> TNode {
        TNode::Text {
            content: content.into(),
            span: TSpan::NONE,
        }
    }

    /// The attributes that the reader's `attach_attrs` kept.
    fn generic_attrs(node: &Node) -> Vec<(String, String)> {
        let mut attrs: Vec<(String, String)> = node
            .props
            .iter()
            .filter_map(|(key, value)| match value {
                PropValue::String(value) => {
                    Some((key.strip_prefix("tei:attr:")?.to_string(), value.clone()))
                }
                _ => None,
            })
            .collect();
        // `Properties` iterates in no particular order.
        attrs.sort_unstable();
        if let Some(id) = node.props.get_str(prop::ID) {
            attrs.push(("xml:id".to_string(), id.to_string()));
        }
        if let Some(n) = node.props.get_str("tei:n") {
            attrs.push(("n".to_string(), n.to_string()));
        }
        if let Some(lang) = node.props.get_str(prop::LANGUAGE) {
            attrs.push(("xml:lang".to_string(), lang.to_string()));
        }
        if let Some(corresp) = node.props.get_str("tei:corresp") {
            attrs.push(("corresp".to_string(), corresp.to_string()));
        }
        if let Some(same_as) = node.props.get_str("tei:same-as") {
            attrs.push(("sameAs".to_string(), same_as.to_string()));
        }
        attrs
    }

    /// Re-emit a `style:align` value as the matching TEI `rend` value, if
    /// present (the inverse of `align_from_rend` on the reader side).
    fn rend_from_align(node: &Node) -> Option<(String, String)> {
        node.props
            .get_str(prop::STYLE_ALIGN)
            .map(|align| ("rend".to_string(), align.to_string()))
    }

    /// Re-emit a generic `span` node tagged with `tei:tag` (see the reader
    /// module's `generic_span`) back to its original TEI element name, with
    /// any element-specific attributes it carried restored.
    fn write_generic_span(
        node: &Node,
        mut attrs: Vec<(String, String)>,
        w: &mut Warnings,
    ) -> Vec<TNode> {
        let tag = match node.props.get_str("tei:tag") {
            Some(tag) => tag,
            None => return mixed(&node.children, w),
        };
        match tag {
            "date" => {
                if let Some(when) = node.props.get_str("tei:when") {
                    attrs.push(("when".to_string(), when.to_string()));
                }
            }
            "num" => {
                if let Some(value) = node.props.get_str("tei:value") {
                    attrs.push(("value".to_string(), value.to_string()));
                }
            }
            "measure" => {
                if let Some(unit) = node.props.get_str("tei:unit") {
                    attrs.push(("unit".to_string(), unit.to_string()));
                }
                if let Some(quantity) = node.props.get_str("tei:quantity") {
                    attrs.push(("quantity".to_string(), quantity.to_string()));
                }
            }
            "milestone" => {
                if let Some(unit) = node.props.get_str("tei:unit") {
                    attrs.push(("unit".to_string(), unit.to_string()));
                }
            }
            "gap" => {
                if let Some(reason) = node.props.get_str("tei:reason") {
                    attrs.push(("reason".to_string(), reason.to_string()));
                }
                if let Some(extent) = node.props.get_str("tei:extent") {
                    attrs.push(("extent".to_string(), extent.to_string()));
                }
            }
            "space" => {
                if let Some(extent) = node.props.get_str("tei:extent") {
                    attrs.push(("extent".to_string(), extent.to_string()));
                }
            }
            "title" => {
                if let Some(level) = node.props.get_str("tei:level") {
                    attrs.push(("level".to_string(), level.to_string()));
                }
            }
            "language" => {
                if let Some(ident) = node.props.get_str("tei:ident") {
                    attrs.push(("ident".to_string(), ident.to_string()));
                }
            }
            "change" => {
                if let Some(when) = node.props.get_str("tei:when") {
                    attrs.push(("when".to_string(), when.to_string()));
                }
            }
            _ => {}
        }
        vec![tei_element(tag, attrs, mixed(&node.children, w))]
    }

    /// Convert one rescribe IR (block-level) node into zero or more TEI AST
    /// nodes.
    fn write_node(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        if is_inline(node) {
            return write_inline(node, w);
        }
        let level = w.head_level;
        if node.kind.as_str() == node::HEADING
            && let Some(own) = node.props.get_int(prop::LEVEL)
            && own != level
        {
            w.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedProperty(prop::LEVEL.to_string()),
                format!(
                    "a heading of level {own} reads back as level {level}: in TEI, that is up to \
                     the division it is in"
                ),
            ));
        }
        w.head_level = head_level_in(node);
        let mut out = write_block(node, w);
        w.head_level = level;
        restore_entity_refs(node, &mut out);
        warn_lost_props(node, w);
        out
    }

    fn write_block(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        let attrs = generic_attrs(node);
        match node.kind.as_str() {
            node::DOCUMENT => blocks(&node.children, w),

            node::DIV => {
                let mut div_attrs = attrs;
                if let Some(align) = rend_from_align(node) {
                    div_attrs.push(align);
                }
                let name = match node.props.get_str("tei:type") {
                    Some("verse") => "lg",
                    Some("sp") => "sp",
                    Some("epigraph") => "epigraph",
                    Some("argument") => "argument",
                    // No dedicated `tei:type` — this may be a `generic_div`
                    // (an unrecognized block-level element raw-preserved by
                    // the reader's catch-all, see the reader module's
                    // `generic_div`); re-emit its original tag name if so,
                    // falling back to plain `div`.
                    _ => node.props.get_str("tei:tag").unwrap_or("div"),
                };
                // An element this translation doesn't know may hold text.
                let is_known = matches!(
                    name,
                    "div"
                        | "div1"
                        | "div2"
                        | "div3"
                        | "div4"
                        | "div5"
                        | "div6"
                        | "lg"
                        | "sp"
                        | "epigraph"
                        | "argument"
                );
                let children = if is_known {
                    blocks(&node.children, w)
                } else {
                    mixed(&node.children, w)
                };
                vec![tei_element(name, div_attrs, children)]
            }

            // `<listBibl>`'s content model is `(head?, (bibl|biblStruct|
            // biblFull|listBibl)+)`, which already has room for a bare `<head>`
            // — unlike JATS's `<ref-list>`, no special title-unwrapping is
            // needed here; the ordinary `node::HEADING` arm below already
            // produces exactly that.
            node::BIBLIOGRAPHY => vec![tei_element("listBibl", attrs, blocks(&node.children, w))],

            node::BIBLIOGRAPHY_ENTRY => vec![write_bibliography_entry(node, w)],

            // A `bibliography_field` shouldn't normally appear outside a
            // `BIBLIOGRAPHY_ENTRY`'s own children (handled directly by
            // `write_bibliography_entry`/`write_entry_children`, not through
            // this dispatch), but delegate to the same field writer defensively
            // rather than falling to the generic "recurse into children"
            // catch-all below, which would drop the field's role/tag entirely.
            node::BIBLIOGRAPHY_FIELD => vec![write_bibliography_field(node, None, w)],

            node::HEADING => vec![tei_element("head", attrs, mixed(&node.children, w))],

            node::PARAGRAPH => {
                let mut p_attrs = attrs;
                let name = match node.props.get_str("tei:type") {
                    Some("line") => "l",
                    Some("speaker") => "speaker",
                    Some("stage") => "stage",
                    Some("byline") => "byline",
                    Some("dateline") => "dateline",
                    Some("salute") => "salute",
                    Some("signed") => "signed",
                    Some("trailer") => "trailer",
                    _ => match node.props.get_str("tei:tag") {
                        Some("ab") => "ab",
                        _ => "p",
                    },
                };
                if node.props.get_str("tei:tag") != Some("ab")
                    && let Some(align) = rend_from_align(node)
                {
                    p_attrs.push(align);
                }
                vec![tei_element(name, p_attrs, mixed(&node.children, w))]
            }

            node::BLOCKQUOTE => {
                let name = node.props.get_str("tei:tag").unwrap_or("quote");
                vec![tei_element(name, attrs, mixed(&node.children, w))]
            }

            node::LIST => {
                if node.props.get_str("tei:type") == Some("castList") {
                    return vec![tei_element("castList", attrs, blocks(&node.children, w))];
                }
                let ordered = node.props.get_bool(prop::ORDERED).unwrap_or(false);
                let mut list_attrs = attrs;
                if let Some(t) = node.props.get_str("tei:type") {
                    list_attrs.push(("type".to_string(), t.to_string()));
                }
                if ordered && node.props.get_str("tei:type") != Some("ordered") {
                    list_attrs.push(("rend".to_string(), "numbered".to_string()));
                }
                vec![tei_element("list", list_attrs, blocks(&node.children, w))]
            }

            node::LIST_ITEM => {
                let name = match node.props.get_str("tei:tag") {
                    Some("label") => "label",
                    Some("castItem") => "castItem",
                    _ => "item",
                };
                vec![tei_element(name, attrs, mixed(&node.children, w))]
            }

            node::DEFINITION_LIST => vec![tei_element("gloss", attrs, mixed(&node.children, w))],

            node::DEFINITION_TERM => vec![tei_element("term", attrs, mixed(&node.children, w))],

            node::DEFINITION_DESC => {
                let name = node.props.get_str("tei:tag").unwrap_or("def");
                vec![tei_element(name, attrs, mixed(&node.children, w))]
            }

            node::CODE_BLOCK => {
                let content = string_content(node, prop::CONTENT);
                vec![tei_element("eg", attrs, content)]
            }

            node::TABLE => vec![tei_element("table", attrs, blocks(&node.children, w))],

            node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                // TEI doesn't have thead/tbody, pass through.
                blocks(&node.children, w)
            }

            node::TABLE_ROW => vec![tei_element("row", attrs, blocks(&node.children, w))],

            node::TABLE_CELL => {
                let mut cell_attrs = attrs;
                table_cell_dims(node, &mut cell_attrs);
                vec![tei_element("cell", cell_attrs, mixed(&node.children, w))]
            }

            node::TABLE_HEADER => {
                let mut cell_attrs = attrs;
                // Otherwise the source marked it in another way, kept in its attributes.
                if ["tei:attr:rend", "tei:attr:role"]
                    .iter()
                    .all(|key| node.props.get_str(key).is_none())
                {
                    cell_attrs.push(("rend".to_string(), "header".to_string()));
                }
                table_cell_dims(node, &mut cell_attrs);
                vec![tei_element("cell", cell_attrs, mixed(&node.children, w))]
            }

            node::FIGURE => vec![tei_element("figure", attrs, blocks(&node.children, w))],

            "figcaption" => vec![tei_element("figDesc", attrs, mixed(&node.children, w))],

            node::HORIZONTAL_RULE => vec![tei_element("pb", attrs, vec![])],

            node::FOOTNOTE_DEF => {
                let mut note_attrs = attrs;
                if let Some(place) = node.props.get_str("tei:place") {
                    note_attrs.push(("place".to_string(), place.to_string()));
                }
                if let Some(t) = node.props.get_str("tei:type") {
                    note_attrs.push(("type".to_string(), t.to_string()));
                }
                if let Some(label) = node.props.get_str(prop::LABEL)
                    && node.props.get_str(prop::ID).is_none()
                {
                    note_attrs.push(("xml:id".to_string(), note_id(label)));
                }
                vec![tei_element("note", note_attrs, mixed(&node.children, w))]
            }

            "math_display" => vec![tei_element(
                "formula",
                attrs,
                string_content(node, "math:source"),
            )],

            node::RAW_BLOCK => write_raw(node, w),

            _ => unsupported(node, w),
        }
    }

    /// An `xml:id` for the note with this label, which may not be a valid XML name by itself.
    fn note_id(label: &str) -> String {
        format!("fn-{label}")
    }

    /// Restore `cols`/`rows` attributes onto a `<cell>` from their
    /// raw-preserved `tei:cols`/`tei:rows` properties.
    fn table_cell_dims(node: &Node, attrs: &mut Vec<(String, String)>) {
        if let Some(cols) = node.props.get_str("tei:cols") {
            attrs.push(("cols".to_string(), cols.to_string()));
        }
        if let Some(rows) = node.props.get_str("tei:rows") {
            attrs.push(("rows".to_string(), rows.to_string()));
        }
    }

    /// Restore `url`/`width`/`height` attributes onto a `<graphic>` element.
    fn graphic_url_attrs(node: &Node, attrs: &mut Vec<(String, String)>, w: &mut Warnings) {
        for key in [prop::ALT, prop::TITLE] {
            if node
                .props
                .get_str(key)
                .is_some_and(|value| !value.is_empty())
            {
                w.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::UnsupportedProperty(key.to_string()),
                    format!("dropped the `{key}` of an image"),
                ));
            }
        }
        if let Some(url) = node.props.get_str(prop::URL) {
            attrs.push(("url".to_string(), url.to_string()));
        }
        if let Some(width) = node.props.get_str("tei:width") {
            attrs.push(("width".to_string(), width.to_string()));
        }
        if let Some(height) = node.props.get_str("tei:height") {
            attrs.push(("height".to_string(), height.to_string()));
        }
    }

    /// Convert one rescribe IR (inline-level) node into zero or more TEI AST
    /// nodes.
    fn write_inline(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        if !is_inline(node) && node.kind.as_str() != node::IMAGE {
            return write_node(node, w);
        }
        let mut out = write_run(node, w);
        restore_entity_refs(node, &mut out);
        warn_lost_props(node, w);
        out
    }

    fn write_run(node: &Node, w: &mut Warnings) -> Vec<TNode> {
        let attrs = generic_attrs(node);
        match node.kind.as_str() {
            node::TEXT => match node.props.get_str(prop::CONTENT) {
                Some(content) => vec![tei_text(content)],
                None => Vec::new(),
            },

            node::EMPHASIS => {
                // A `tei:rend` prop (attached by the reader when it saw a `rend`
                // value on `<hi>` it didn't otherwise recognize) takes priority
                // over the default "italic" mapping, so an unrecognized rend
                // value round-trips rather than being silently coerced.
                if let Some(name @ "emph") = node.props.get_str("tei:tag") {
                    return vec![tei_element(name, attrs, mixed(&node.children, w))];
                }
                let rend = node.props.get_str("tei:rend").unwrap_or("italic");
                hi_element(rend, attrs, node, w)
            }
            node::STRONG => hi_element("bold", attrs, node, w),
            node::UNDERLINE => hi_element("underline", attrs, node, w),
            node::STRIKEOUT => hi_element("strike", attrs, node, w),
            node::SUBSCRIPT => hi_element("sub", attrs, node, w),
            node::SUPERSCRIPT => hi_element("sup", attrs, node, w),
            node::SMALL_CAPS => hi_element("sc", attrs, node, w),

            node::CODE => {
                let mut children = string_content(node, prop::CONTENT);
                children.extend(mixed(&node.children, w));
                vec![tei_element("code", attrs, children)]
            }

            node::SPAN => write_generic_span(node, attrs, w),

            node::LINK => {
                let mut link_attrs = attrs;
                if let Some(url) = node.props.get_str(prop::URL) {
                    link_attrs.push(("target".to_string(), url.to_string()));
                }
                let name = node.props.get_str("tei:tag").unwrap_or("ref");
                vec![tei_element(name, link_attrs, mixed(&node.children, w))]
            }

            node::LINE_BREAK => vec![tei_element("lb", attrs, vec![])],

            node::SOFT_BREAK => vec![tei_text(" ")],

            node::IMAGE => {
                let mut graphic_attrs = attrs;
                graphic_url_attrs(node, &mut graphic_attrs, w);
                vec![tei_element(
                    "graphic",
                    graphic_attrs,
                    mixed(&node.children, w),
                )]
            }

            "math_inline" => {
                let mut formula_attrs = attrs;
                formula_attrs.push(("type".to_string(), "inline".to_string()));
                vec![tei_element(
                    "formula",
                    formula_attrs,
                    string_content(node, "math:source"),
                )]
            }

            node::QUOTED => vec![tei_element("q", attrs, mixed(&node.children, w))],

            node::FOOTNOTE_REF => match node.props.get_str(prop::LABEL) {
                Some(label) => {
                    let mut ref_attrs = attrs;
                    ref_attrs.push(("target".to_string(), format!("#{}", note_id(label))));
                    vec![tei_element("ref", ref_attrs, vec![])]
                }
                None => unsupported(node, w),
            },

            node::RAW_INLINE => match node.props.get_str("tei:entity") {
                Some(name) => vec![TNode::EntityRef {
                    name: name.to_string(),
                    replacement: None,
                    span: TSpan::NONE,
                }],
                None => write_raw(node, w),
            },

            _ => unsupported(node, w),
        }
    }

    fn hi_element(
        rend: &str,
        mut attrs: Vec<(String, String)>,
        node: &Node,
        w: &mut Warnings,
    ) -> Vec<TNode> {
        attrs.push(("rend".to_string(), rend.to_string()));
        vec![tei_element("hi", attrs, mixed(&node.children, w))]
    }

    /// Write a `bibliography_entry` node back to `<biblStruct>`/`<bibl>`/
    /// `<monogr>`/`<series>` (see the reader module's `build_bibliography_entry`
    /// /`convert_biblio_field`'s `"monogr" | "series"` arm). `tei:tag` (set by
    /// every entry-producing arm of the reader) picks which element to
    /// re-emit, defaulting to `<biblStruct>` for an entry built by a non-TEI
    /// producer.
    ///
    /// - `"bibl"`: the loose, mixed-content form — fields and free text/nested
    ///   entries are written flat, in original document order, with no
    ///   `<analytic>`/`<imprint>` wrapping.
    /// - `"monogr"`/`"series"`: direct children of the entry, in original
    ///   order; for `"monogr"` specifically, `publisher`/`publisher_location`
    ///   fields (plus the entry's own resolved date, if any) are pulled into a
    ///   required `<imprint>` wrapper — TEI's own `monogr` content model groups
    ///   publication facts there — rather than left as direct `monogr` children.
    /// - anything else (`"biblStruct"`, or an entry from a non-TEI producer):
    ///   direct field children are the analytic level's own fields, wrapped in
    ///   `<analytic>` only when the entry also has nested `monogr`/`series`
    ///   children (see the reader module's `is_biblio_field_wrapper`'s doc
    ///   comment for why this pairing determines the wrap) — a "flat" entry
    ///   with no nested structure at all emits its fields directly instead of
    ///   inventing an `<analytic>` wrapper with no monogr/series counterpart.
    ///
    /// `prop::DATE` becomes a leading `<date>` child (see `write_citation_date`)
    /// — for `"monogr"` this lands inside the `<imprint>` wrapper alongside
    /// `publisher`/`pubPlace`; for every other tag it's the first child of
    /// whichever direct-field group it belongs to. Mirrors the "dates move to a
    /// canonical position rather than an exact original slot" precedent already
    /// established by jats-fmt's `write_bibliography_entry`.
    fn write_bibliography_entry(node: &Node, w: &mut Warnings) -> TNode {
        let mut entry = bibliography_entry(node, w);
        restore_entity_refs(node, std::slice::from_mut(&mut entry));
        entry
    }

    fn bibliography_entry(node: &Node, w: &mut Warnings) -> TNode {
        let attrs = generic_attrs(node);
        let tag = node.props.get_str("tei:tag").unwrap_or("biblStruct");
        let date_kid = match node.props.get(prop::DATE) {
            Some(PropValue::Map(map)) => Some(write_citation_date(
                map,
                node.props.get_str("tei:date-attr").unwrap_or("when"),
                node.props.get_str("tei:date-text"),
            )),
            _ => None,
        };

        match tag {
            "bibl" => {
                let mut kids: Vec<TNode> = date_kid.into_iter().collect();
                write_entry_children(&node.children, None, None, None, &mut kids, w);
                tei_element("bibl", attrs, kids)
            }
            "series" => {
                let mut kids: Vec<TNode> = date_kid.into_iter().collect();
                write_entry_children(&node.children, Some("s"), None, None, &mut kids, w);
                tei_element("series", attrs, kids)
            }
            "monogr" => {
                let mut imprint_kids: Vec<TNode> = date_kid.into_iter().collect();
                let mut kids = Vec::new();
                write_entry_children(
                    &node.children,
                    Some("m"),
                    Some(&mut imprint_kids),
                    None,
                    &mut kids,
                    w,
                );
                if !imprint_kids.is_empty() {
                    kids.push(tei_element("imprint", vec![], imprint_kids));
                }
                tei_element("monogr", attrs, kids)
            }
            _ => {
                let mut direct: Vec<TNode> = date_kid.into_iter().collect();
                let mut nested = Vec::new();
                write_entry_children(
                    &node.children,
                    Some("a"),
                    None,
                    Some(&mut nested),
                    &mut direct,
                    w,
                );
                let mut kids = Vec::new();
                if !direct.is_empty() {
                    if !nested.is_empty() {
                        kids.push(tei_element("analytic", vec![], direct));
                    } else {
                        kids.extend(direct);
                    }
                }
                kids.extend(nested);
                tei_element(tag, attrs, kids)
            }
        }
    }

    /// Write an entry/monogr/series/bibl's own direct children — fields, nested
    /// entries, and free inline content (the loose `<bibl>` mixed-content case)
    /// — in original document order into `out`.
    ///
    /// `imprint_out`, when given, receives `publisher`/`publisher_location`
    /// fields instead of `out` (the `<monogr>` case — see
    /// `write_bibliography_entry`). `nested_out`, when given, receives nested
    /// `bibliography_entry` children (`<monogr>`/`<series>`) instead of `out`,
    /// so the caller can decide separately whether to wrap the remaining direct
    /// fields in `<analytic>` (the `"biblStruct"`-shaped default case).
    ///
    /// A `biblScope` `page_first` field immediately followed by its `page_last`
    /// sibling (see the reader module's `convert_bibl_scope`) is merged back
    /// into one `<biblScope unit="page" from="…" to="…">` rather than emitting
    /// two separate elements.
    fn write_entry_children(
        children: &[Node],
        default_title_level: Option<&str>,
        mut imprint_out: Option<&mut Vec<TNode>>,
        mut nested_out: Option<&mut Vec<TNode>>,
        out: &mut Vec<TNode>,
        w: &mut Warnings,
    ) {
        let mut iter = children.iter().peekable();
        while let Some(child) = iter.next() {
            if child.kind.as_str() == node::BIBLIOGRAPHY_ENTRY {
                let written = write_bibliography_entry(child, w);
                match nested_out.as_deref_mut() {
                    Some(nested) => nested.push(written),
                    None => out.push(written),
                }
                continue;
            }
            if child.kind.as_str() != node::BIBLIOGRAPHY_FIELD {
                out.extend(write_inline(child, w));
                continue;
            }
            let role = child.props.get_str(prop::FIELD_ROLE);
            if let Some(imprint) = imprint_out.as_deref_mut()
                && matches!(role, Some("publisher") | Some("publisher_location"))
            {
                imprint.push(write_bibliography_field(child, default_title_level, w));
                continue;
            }
            if child.props.get_str("tei:tag") == Some("biblScope")
                && role == Some("page_first")
                && let Some(next) = iter.next_if(|next| {
                    next.kind.as_str() == node::BIBLIOGRAPHY_FIELD
                        && next.props.get_str("tei:tag") == Some("biblScope")
                        && next.props.get_str(prop::FIELD_ROLE) == Some("page_last")
                })
            {
                let from = field_plain_text(child);
                let to = field_plain_text(next);
                let mut scope_attrs = generic_attrs(child);
                scope_attrs.extend([
                    ("unit".to_string(), "page".to_string()),
                    ("from".to_string(), from),
                    ("to".to_string(), to),
                ]);
                let mut scope = tei_element("biblScope", scope_attrs, vec![]);
                restore_entity_refs(child, std::slice::from_mut(&mut scope));
                out.push(scope);
                continue;
            }
            out.push(write_bibliography_field(child, default_title_level, w));
        }
    }

    /// Concatenate a `bibliography_field`'s plain-text `TEXT` children (used
    /// only for the synthetic `page_first`/`page_last` fields the reader
    /// module's `convert_bibl_scope` builds, which carry exactly one such
    /// child).
    fn field_plain_text(node: &Node) -> String {
        node.children
            .iter()
            .filter_map(|c| {
                if c.kind.as_str() == node::TEXT {
                    c.props.get_str(prop::CONTENT)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Write one `bibliography_field` node back to its originating TEI element.
    /// `tei:tag` (set by every arm of the reader module's
    /// `convert_biblio_field`) takes priority when present, since it names the
    /// exact source element; `prop::FIELD_ROLE` is the fallback for a field
    /// built by a non-TEI producer (a cross-format conversion into TEI).
    ///
    /// `default_title_level` supplies `<title>`'s `@level` when the field
    /// itself carries no raw-preserved `tei:attr:level` — see
    /// `write_bibliography_entry`'s per-tag calls for how the structural
    /// position (analytic/monogr/series) determines this default.
    fn write_bibliography_field(
        node: &Node,
        default_title_level: Option<&str>,
        w: &mut Warnings,
    ) -> TNode {
        let inline_children: Vec<TNode> = mixed(&node.children, w);
        let role = node.props.get_str(prop::FIELD_ROLE).unwrap_or("misc");
        let tag = node
            .props
            .get_str("tei:tag")
            .unwrap_or_else(|| default_tag_for_role(role));
        let mut attrs = generic_attrs(node);
        match tag {
            "title" => {
                let level = node.props.get_str("tei:attr:level").or(default_title_level);
                if let Some(level) = level {
                    attrs.push(("level".to_string(), level.to_string()));
                }
            }
            "idno" => {
                if let Some(scheme) = node.props.get_str(prop::FIELD_SCHEME) {
                    attrs.push(("type".to_string(), scheme.to_string()));
                }
            }
            "biblScope" => {
                if let Some(unit) = node.props.get_str("tei:attr:unit") {
                    attrs.push(("unit".to_string(), unit.to_string()));
                } else if let Some(unit) = match role {
                    "volume" => Some("volume"),
                    "issue" => Some("issue"),
                    _ => None,
                } {
                    attrs.push(("unit".to_string(), unit.to_string()));
                }
            }
            _ => {}
        }
        let mut field = tei_element(tag, attrs, inline_children);
        restore_entity_refs(node, std::slice::from_mut(&mut field));
        field
    }

    /// `prop::FIELD_ROLE`'s standard vocabulary, mapped to the TEI element a
    /// field with no `tei:tag` (i.e. built by a non-TEI producer) should
    /// re-emit as.
    fn default_tag_for_role(role: &str) -> &'static str {
        match role {
            "author" | "editor" => "author",
            "title" => "title",
            "container_title" => "title",
            "publisher" => "publisher",
            "publisher_location" => "pubPlace",
            "edition" => "edition",
            "volume" | "issue" | "page_first" | "page_last" => "biblScope",
            "identifier" => "idno",
            _ => "note",
        }
    }

    /// Format `prop::DATE`'s `year`/`month`/`day` map (see the property's own
    /// doc comment) into a `<date>` element using whichever `att.datable`
    /// attribute `tei:date-attr` (set by the reader module's
    /// `resolve_tei_date`) says was originally used — the inverse of that
    /// resolution. `text`, if the source `<date>` had its own display text
    /// (`tei:date-text`), becomes the element's content; otherwise the
    /// formatted ISO string doubles as the display text, since `<date>`
    /// requires *some* content to be schema-valid prose.
    fn write_citation_date(
        map: &HashMap<String, PropValue>,
        attr_name: &str,
        text: Option<&str>,
    ) -> TNode {
        let as_int = |key: &str| match map.get(key) {
            Some(PropValue::Int(i)) => Some(*i),
            _ => None,
        };
        let year = as_int("year");
        let month = as_int("month");
        let day = as_int("day");
        let iso = match (year, month, day) {
            (Some(y), Some(m), Some(d)) => format!("{y:04}-{m:02}-{d:02}"),
            (Some(y), Some(m), None) => format!("{y:04}-{m:02}"),
            _ => format!("{:04}", year.unwrap_or(0)),
        };
        let display = text.map(str::to_string).unwrap_or_else(|| iso.clone());
        tei_element(
            "date",
            vec![(attr_name.to_string(), iso)],
            vec![tei_text(display)],
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rescribe_core::Properties;

        #[test]
        fn test_emit_empty() {
            let doc = Document {
                content: Node::new(node::DOCUMENT),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };

            let result = emit(&doc).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            assert!(xml.contains("<TEI"));
            assert!(xml.contains("</TEI>"));
        }

        #[test]
        fn test_emit_paragraph() {
            let doc = Document {
                content: Node::new(node::DOCUMENT).child(
                    Node::new(node::PARAGRAPH)
                        .child(Node::new(node::TEXT).prop(prop::CONTENT, "Hello, world!")),
                ),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };

            let result = emit(&doc).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            assert!(xml.contains("<p>Hello, world!</p>"));
        }

        #[test]
        fn test_emit_with_title() {
            let mut metadata = Properties::new();
            metadata.set("title", "Test Document".to_string());

            let doc = Document {
                content: Node::new(node::DOCUMENT),
                resources: Default::default(),
                metadata,
                source: None,
            };

            let result = emit(&doc).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            assert!(xml.contains("<title>Test Document</title>"));
        }

        #[test]
        fn test_emit_formatting() {
            let doc = Document {
                content: Node::new(node::DOCUMENT).child(
                    Node::new(node::PARAGRAPH)
                        .child(
                            Node::new(node::EMPHASIS)
                                .child(Node::new(node::TEXT).prop(prop::CONTENT, "italic")),
                        )
                        .child(Node::new(node::TEXT).prop(prop::CONTENT, " and "))
                        .child(
                            Node::new(node::STRONG)
                                .child(Node::new(node::TEXT).prop(prop::CONTENT, "bold")),
                        ),
                ),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };

            let result = emit(&doc).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            assert!(xml.contains("<hi rend=\"italic\">italic</hi>"));
            assert!(xml.contains("<hi rend=\"bold\">bold</hi>"));
        }

        #[test]
        fn test_emit_xml_id_and_n() {
            let doc = Document {
                content: Node::new(node::DOCUMENT).child(
                    Node::new(node::DIV)
                        .prop(prop::ID, "d1")
                        .prop("tei:n", "1")
                        .child(Node::new(node::PARAGRAPH)),
                ),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };

            let result = emit(&doc).unwrap();
            let xml = String::from_utf8(result.value).unwrap();
            assert!(xml.contains("xml:id=\"d1\""));
            assert!(xml.contains("n=\"1\""));
        }

        #[test]
        fn test_roundtrip_through_reader() {
            let tei = r#"<?xml version="1.0"?>
<TEI><text><body><p>Hello <hi rend="italic">world</hi></p></body></text></TEI>"#;
            let parsed = super::super::read::parse(tei).unwrap();
            let emitted = emit(&parsed.value).unwrap();
            let xml = String::from_utf8(emitted.value).unwrap();
            assert!(xml.contains("<p>Hello <hi rend=\"italic\">world</hi></p>"));
        }

        #[test]
        fn test_roundtrip_xml_id_n_and_entity() {
            let tei = r#"<TEI><text><body><div xml:id="d1" n="2"><p>a &custom; b</p></div></body></text></TEI>"#;
            let parsed = super::super::read::parse(tei).unwrap();
            let emitted = emit(&parsed.value).unwrap();
            let xml = String::from_utf8(emitted.value).unwrap();
            assert!(xml.contains("xml:id=\"d1\""));
            assert!(xml.contains("n=\"2\""));
            assert!(xml.contains("&custom;"));
        }

        /// Read and write a document, check that it comes out as `expected` and give the warnings.
        fn check_document(tei: &str, expected: &str) -> Vec<FidelityWarning> {
            let parsed = super::super::read::parse(tei).unwrap();
            let emitted = emit(&parsed.value).unwrap();
            let xml = String::from_utf8(emitted.value).unwrap();
            let declaration = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";
            assert_eq!(xml, format!("{declaration}{expected}"));
            let mut warnings = parsed.warnings;
            warnings.extend(emitted.warnings);
            warnings
        }

        const HEADER: &str = "<teiHeader xml:lang=\"en\"><fileDesc><titleStmt>\
             <title>Main</title><title type=\"sub\">Sub</title>\
             <author ref=\"#j\"><persName>Jane</persName></author>\
             <respStmt><resp>a</resp></respStmt><respStmt><resp>b</resp></respStmt></titleStmt>\
             <publicationStmt><publisher>A</publisher><publisher>B; C</publisher>\
             <idno type=\"DOI\">1</idno><idno type=\"ISBN\">2</idno></publicationStmt>\
             <sourceDesc><p>born digital</p></sourceDesc></fileDesc><!-- c -->\
             <profileDesc><textClass><keywords><term>Paris, France</term><term>x</term></keywords>\
             </textClass></profileDesc>\
             <revisionDesc><change>Fixed: typo</change></revisionDesc></teiHeader>";

        #[test]
        fn a_document_survives_a_round_trip() {
            let tei = format!(
                "<?xml-model href=\"tei.rng\"?><!-- a --><!DOCTYPE TEI [<!ENTITY b \"u\">]>\
                 <TEI xmlns=\"http://www.tei-c.org/ns/1.0\" xml:id=\"t\" xmlns:m=\"urn:m\">{HEADER}\
                 <text n=\"1\"><front><p>f</p></front>\
                 <body rend=\"&b;\"><formula><m:mi>x</m:mi></formula><!-- c --></body>\
                 <back><p>b</p></back></text></TEI><!-- z -->"
            );
            let warnings = check_document(&tei, &tei);
            assert!(warnings.is_empty(), "{warnings:?}");
        }

        #[test]
        fn repeated_header_fields_are_all_kept() {
            let tei = format!("<TEI>{HEADER}<text><body/></text></TEI>");
            let mut doc = super::super::read::parse(&tei).unwrap().value;
            for (key, value) in [
                ("title", "Main"),
                ("subtitle", "Sub"),
                ("author", "Jane"),
                ("publisher", "A; B; C"),
                ("idno", "1; 2"),
                ("respStmt", "a; b"),
            ] {
                assert_eq!(doc.metadata.get_str(key), Some(value));
            }
            assert!(!doc.metadata.contains("persName_raw"));

            // The header has to be made anew, still with everything there is a field for.
            doc.metadata.set("title", "New");
            let emitted = emit(&doc).unwrap();
            assert_eq!(emitted.warnings.len(), 1, "{:?}", emitted.warnings);
            let xml = String::from_utf8(emitted.value).unwrap();
            for part in [
                "<title>New</title><title type=\"sub\">Sub</title><author>Jane</author>\
                 <respStmt><resp>a</resp></respStmt><respStmt><resp>b</resp></respStmt></titleStmt>",
                "<publisher>A</publisher><publisher>B; C</publisher>",
                "<term>Paris, France</term><term>x</term>",
                "<change>Fixed: typo</change>",
            ] {
                assert!(xml.contains(part), "{part} in {xml}");
            }
        }

        #[test]
        fn encoded_input_is_decoded() {
            let tei = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\
                <TEI><text><body><p>\xE9</p></body></text></TEI>";
            let parsed = super::super::read::parse_bytes(tei).unwrap();
            assert!(parsed.warnings.is_empty());
            let xml = String::from_utf8(emit(&parsed.value).unwrap().value).unwrap();
            assert!(xml.contains("<p>\u{e9}</p>"));
        }

        #[test]
        fn entity_text_is_limited() {
            let tei = format!(
                "<!DOCTYPE TEI [<!ENTITY e \"{}\">]><TEI><text><body><p>{}</p></body></text></TEI>",
                "x".repeat(1 << 20),
                "&e;".repeat(1000)
            );
            let parsed = super::super::read::parse(&tei).unwrap();
            assert_eq!(parsed.warnings.len(), 984);
        }

        #[test]
        fn what_xml_cannot_hold_is_replaced_with_a_warning() {
            let doc = Document {
                content: Node::new(node::DOCUMENT).child(
                    Node::new(node::PARAGRAPH)
                        .child(Node::new(node::TEXT).prop(prop::CONTENT, "a\u{1}b"))
                        .child(Node::new(node::SPAN).prop("tei:tag", "x y")),
                ),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };
            let emitted = emit(&doc).unwrap();
            assert_eq!(emitted.warnings.len(), 1);
            let xml = String::from_utf8(emitted.value).unwrap();
            assert!(xml.contains("<p>a\u{FFFD}b<x_y/></p>"), "{xml}");
        }

        #[test]
        fn lost_properties_are_reported() {
            let doc = Document {
                content: Node::new(node::DOCUMENT)
                    .child(Node::new(node::HEADING).prop(prop::LEVEL, 3i64))
                    .child(
                        Node::new(node::PARAGRAPH)
                            .child(Node::new(node::QUOTED).prop(prop::QUOTE_TYPE, "single")),
                    ),
                resources: Default::default(),
                metadata: Properties::new(),
                source: None,
            };
            assert_eq!(emit(&doc).unwrap().warnings.len(), 2);
        }

        /// Read and write `body`, and check that it comes out unchanged.
        fn assert_body_unchanged(body: &str) {
            let tei = format!("<TEI><text><body>{body}</body></text></TEI>");
            let parsed = super::super::read::parse(&tei).unwrap();
            let emitted = emit(&parsed.value).unwrap();
            let xml = String::from_utf8(emitted.value).unwrap();
            assert!(xml.contains(&format!("<body>{body}</body>")), "{xml}");
        }

        #[test]
        fn body_content_survives_a_round_trip() {
            for body in [
                "<p><hi rend=\"bold\">a</hi> <hi rend=\"bold\">b</hi></p>",
                "<p facs=\"#f1\" resp=\"#ed\">a</p>",
                "<p>a<note place=\"foot\">b <hi rend=\"italic\">c</hi></note></p>",
                "<list><item>a <hi rend=\"italic\">b</hi> c</item></list>",
                "<table><row><cell role=\"label\">a</cell><cell>b</cell></row></table>",
                "<div2><head>a</head><p>b</p><lb/><gap reason=\"lost\"/></div2>",
                "<p>a <ptr target=\"#b\"/> <emph>c</emph></p>",
                "<formula notation=\"mathml\"><math><mi>x</mi></math></formula>",
                "<cit><quote>a</quote><bibl>b</bibl></cit>",
                "<p><w>a</w><c> </c><w>b</w></p>",
                "<p>a<hi rend=\"italic\"> </hi>b<hi rend=\"bold\"> c </hi></p>",
                "<p>a<!-- b --><?c d?></p>",
                "<p><ref cert=\"&amp;c;\" target=\"&base;/x\">a</ref></p>",
            ] {
                assert_body_unchanged(body);
            }
        }

        #[test]
        fn deep_nesting_is_kept_as_raw_xml() {
            let depth = 5_000;
            let body = "<div>".repeat(depth) + "<p>a</p>" + &"</div>".repeat(depth);
            assert_body_unchanged(&body);
        }

        #[test]
        fn test_roundtrip_biblstruct_markup_survives() {
            // A
            // `<hi>` nested inside an `<analytic>` `<title>` must survive
            // parse -> emit -> reparse -> emit byte-for-byte, and the second
            // generation's output must be stable (proving `bibliography_field`
            // children are ordinary markup-capable inline nodes, not a flat
            // string property).
            let tei = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEI xmlns="http://www.tei-c.org/ns/1.0"><text><body><listBibl><biblStruct><analytic><title level="a">Foo <hi rend="italic">Bar</hi></title></analytic><monogr><title level="m">Some Journal</title></monogr></biblStruct></listBibl></body></text></TEI>"#;
            let parsed = super::super::read::parse(tei).unwrap();
            let emitted = emit(&parsed.value).unwrap();
            let xml1 = String::from_utf8(emitted.value).unwrap();
            assert!(xml1.contains("<hi rend=\"italic\">Bar</hi>"));

            let reparsed = super::super::read::parse(&xml1).unwrap();
            let emitted2 = emit(&reparsed.value).unwrap();
            let xml2 = String::from_utf8(emitted2.value).unwrap();
            assert_eq!(
                xml1, xml2,
                "output must be stable across a second round trip"
            );
        }
    }
}

#[cfg(all(feature = "reader-ast", feature = "rescribe"))]
pub use read::{parse, parse_bytes};

#[cfg(all(feature = "writer-builder", feature = "rescribe"))]
pub use write::emit;
