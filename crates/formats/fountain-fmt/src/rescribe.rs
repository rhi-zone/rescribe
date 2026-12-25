//! AST↔`rescribe::Document` translation for Fountain.
//!
//! Source details without a cross-format meaning are in `fountain:` properties.

#[cfg(feature = "reader-ast")]
mod read {
    use std::collections::HashMap;

    use crate::ast::{character_extension, location_type, plain_text, time_of_day};
    use crate::emit::dialogue_role;
    use crate::events::{DialogueGroup, DialogueRole};
    use crate::{Block, BlockKind, FountainDoc, Inline};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, PropValue,
        Properties, Severity, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse a Fountain document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_options(input, &ParseOptions::default())
    }

    /// Parse a Fountain document with custom options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (fountain, diagnostics) = crate::parse(input);
        let warnings = diagnostics
            .into_iter()
            .map(|d| {
                FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(d.code.to_string()),
                    d.message,
                )
            })
            .collect();
        let root = Node::new(node::DOCUMENT).children(blocks_to_nodes(&fountain.blocks));
        let doc = Document::new()
            .with_content(root)
            .with_metadata(metadata(&fountain));
        Ok(ConversionResult::with_warnings(doc, warnings))
    }

    /// Each field becomes `fountain:{key}`, for lookup. `fountain:title_page`
    /// has the fields as written, for output.
    fn metadata(fountain: &FountainDoc) -> Properties {
        let mut metadata = Properties::new();
        let mut fields = Vec::new();
        for field in &fountain.title_page {
            metadata.set(
                super::metadata_key(&field.key),
                field.value.trim_start_matches('\n').to_string(),
            );
            fields.push(PropValue::Map(HashMap::from([
                ("key".to_string(), PropValue::String(field.key.clone())),
                ("value".to_string(), PropValue::String(field.value.clone())),
            ])));
        }
        if !fields.is_empty() {
            metadata.set(super::TITLE_PAGE, PropValue::List(fields));
        }
        if fountain.leading_blank_lines > 0 {
            metadata.set(
                super::LEADING_BLANK_LINES,
                fountain.leading_blank_lines as i64,
            );
        }
        if fountain.trailing_blank_lines > 0 {
            metadata.set(
                super::TRAILING_BLANK_LINES,
                fountain.trailing_blank_lines as i64,
            );
        }
        metadata
    }

    fn blocks_to_nodes(blocks: &[Block]) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut group = DialogueGroup::default();
        for (i, block) in blocks.iter().enumerate() {
            let role = dialogue_role(&block.kind);
            group.place(role, block.blank_lines);
            let mut node = block_to_node(block);
            // Only spacing that differs from the default on the way back.
            let usual = usize::from(i > 0 && role != DialogueRole::Speech);
            if block.blank_lines != usual {
                node = node.prop("fountain:blank_lines", block.blank_lines as i64);
            }
            if let BlockKind::Character { dual, .. } = block.kind {
                let mut block = Node::new(node::DIV).prop("fountain:type", "dialogue_block");
                if dual {
                    block = block.prop("fountain:dual", true);
                }
                nodes.push(block.child(node));
            } else if group.is_open()
                && let Some(block) = nodes.last_mut()
            {
                block.children.push(node);
            } else {
                nodes.push(node);
            }
        }
        nodes
    }

    fn element(kind: &str, fountain_type: &str, content: &[Inline]) -> Node {
        Node::new(kind)
            .prop("fountain:type", fountain_type)
            .children(content.iter().map(inline_to_node))
    }

    /// Notes and boneyards after the element's closer go in a span at its end.
    fn with_trailing(node: Node, trailing: &[Inline]) -> Node {
        if trailing.is_empty() {
            node
        } else {
            node.child(element(node::SPAN, super::TRAILING, trailing))
        }
    }

    fn forced(node: Node, forced: bool) -> Node {
        if forced {
            node.prop("fountain:forced", true)
        } else {
            node
        }
    }

    fn block_to_node(block: &Block) -> Node {
        match &block.kind {
            BlockKind::SceneHeading {
                content,
                number,
                trailing,
                forced: is_forced,
            } => {
                let text = plain_text(content);
                let mut node =
                    element(node::HEADING, "scene_heading", content).prop(prop::LEVEL, 2i64);
                if let Some(location) = location_type(&text) {
                    node = node.prop("fountain:location_type", location);
                }
                if let Some(time) = time_of_day(&text) {
                    node = node.prop("fountain:time_of_day", time);
                }
                if let Some(number) = number {
                    node = node.prop("fountain:scene_number", number.as_str());
                }
                forced(with_trailing(node, trailing), *is_forced)
            }
            BlockKind::Action {
                content,
                forced: is_forced,
            } => forced(element(node::PARAGRAPH, "action", content), *is_forced),
            BlockKind::Character {
                content,
                forced: is_forced,
                dual,
                trailing,
            } => {
                let mut node = element(node::PARAGRAPH, "character", content);
                if let Some(extension) = character_extension(&plain_text(content)) {
                    node = node.prop("fountain:extension", extension);
                }
                if *dual {
                    node = node.prop("fountain:dual", true);
                }
                forced(with_trailing(node, trailing), *is_forced)
            }
            BlockKind::Dialogue { content } => element(node::PARAGRAPH, "dialogue", content),
            BlockKind::Parenthetical { content } => {
                element(node::PARAGRAPH, "parenthetical", content)
            }
            BlockKind::Transition {
                content,
                forced: is_forced,
            } => forced(element(node::PARAGRAPH, "transition", content), *is_forced),
            BlockKind::Centered { content, trailing } => {
                let node =
                    element(node::PARAGRAPH, "centered", content).prop(prop::STYLE_ALIGN, "center");
                with_trailing(node, trailing)
            }
            BlockKind::Lyric { content } => element(node::PARAGRAPH, "lyric", content),
            BlockKind::Synopsis { content } => element(node::PARAGRAPH, "synopsis", content),
            BlockKind::Section { level, content } => {
                element(node::HEADING, "section", content).prop(prop::LEVEL, *level as i64)
            }
            BlockKind::Note { text } => Node::new(node::PARAGRAPH)
                .prop("fountain:type", "note")
                .child(Node::new(node::TEXT).prop(prop::CONTENT, text.as_str())),
            BlockKind::PageBreak { equals } => {
                let node = Node::new(node::HORIZONTAL_RULE).prop("fountain:type", "page_break");
                if *equals == 3 {
                    node
                } else {
                    node.prop("fountain:equals", *equals as i64)
                }
            }
            BlockKind::Boneyard { text, same_line } => {
                let node = Node::new(node::RAW_BLOCK)
                    .prop(prop::FORMAT, "fountain")
                    .prop("fountain:type", "boneyard")
                    .prop(prop::CONTENT, text.as_str());
                if *same_line {
                    node.prop("fountain:same_line", true)
                } else {
                    node
                }
            }
        }
    }

    fn inline_to_node(inline: &Inline) -> Node {
        let styled = |kind: &str, content: &[Inline]| {
            Node::new(kind).children(content.iter().map(inline_to_node))
        };
        match inline {
            Inline::Text { text, .. } => Node::new(node::TEXT).prop(prop::CONTENT, text.as_str()),
            Inline::Bold { content, .. } => styled(node::STRONG, content),
            Inline::Italic { content, .. } => styled(node::EMPHASIS, content),
            Inline::Underline { content, .. } => styled(node::UNDERLINE, content),
            Inline::Note { text, .. } => Node::new(node::SPAN)
                .prop("fountain:type", "note")
                .child(Node::new(node::TEXT).prop(prop::CONTENT, text.as_str())),
            Inline::Boneyard { text, .. } => Node::new(node::RAW_INLINE)
                .prop(prop::FORMAT, "fountain")
                .prop("fountain:type", "boneyard")
                .prop(prop::CONTENT, text.as_str()),
            Inline::LineBreak { .. } => Node::new(node::LINE_BREAK),
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use std::collections::{HashMap, HashSet};

    use crate::ast::plain_text;
    use crate::scan;
    use crate::{Block, BlockKind, FountainDoc, Inline, Span, TitleField};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Properties, Severity, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Emit a document as Fountain.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit_with_options(doc, &EmitOptions::default())
    }

    /// Emit a document as Fountain with custom options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        let mut converter = Converter::default();
        converter.block(&doc.content);
        let blank_lines = |name| doc.metadata.get_int(name).unwrap_or(0).max(0) as usize;
        let fountain = FountainDoc {
            leading_blank_lines: blank_lines(super::LEADING_BLANK_LINES),
            title_page: title_page(&doc.metadata, &mut converter.warnings),
            blocks: converter.blocks,
            trailing_blank_lines: blank_lines(super::TRAILING_BLANK_LINES),
            span: Span::NONE,
        };
        Ok(ConversionResult::with_warnings(
            crate::build(&fountain).into_bytes(),
            converter.warnings,
        ))
    }

    /// The title page being collected from the document's metadata.
    struct TitlePage<'w> {
        /// Each with the name of its metadata property.
        fields: Vec<(String, TitleField)>,
        /// Values written so far, by [`super::metadata_key`].
        written: HashMap<String, String>,
        warnings: &'w mut Vec<FidelityWarning>,
    }

    impl TitlePage<'_> {
        fn warn(&mut self, name: &str, reason: &str) {
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedProperty(name.to_string()),
                format!("metadata {name} {reason}"),
            ));
        }

        fn push(&mut self, name: &str, key: &str, value: String) {
            self.written.insert(
                super::metadata_key(key),
                value.trim_start_matches('\n').to_string(),
            );
            let field = TitleField {
                key: key.to_string(),
                value,
                span: Span::NONE,
            };
            self.fields.push((name.to_string(), field));
        }

        /// Write the metadata property `name` as the field `key`.
        fn add(&mut self, name: &str, key: &str, value: &PropValue) {
            let Some(text) = value_text(value) else {
                return self.warn(name, "has a value that is not text; omitted");
            };
            if let Some(written) = self.written.get(&super::metadata_key(key)) {
                if *written != text {
                    self.warn(name, "differs from the title page's value; omitted");
                }
                return;
            }
            if text.lines().skip(1).any(|line| line.trim().is_empty()) {
                self.warn(
                    name,
                    "has empty lines, which a title page can't; omitted them",
                );
            }
            self.push(name, key, text);
        }
    }

    /// Lists become one line per item.
    fn value_text(value: &PropValue) -> Option<String> {
        match value {
            PropValue::String(text) => Some(text.replace("\r\n", "\n").replace('\r', "\n")),
            PropValue::Int(n) => Some(n.to_string()),
            PropValue::Float(n) => Some(n.to_string()),
            PropValue::Bool(b) => Some(b.to_string()),
            PropValue::List(items) => {
                let items: Option<Vec<_>> = items.iter().map(value_text).collect();
                Some(items?.join("\n"))
            }
            PropValue::Map(_) => None,
        }
    }

    fn title_page(metadata: &Properties, warnings: &mut Vec<FidelityWarning>) -> Vec<TitleField> {
        /// Field, `fountain:` property and generic property.
        const FIELDS: [(&str, &str, &str); 9] = [
            ("Title", "fountain:title", "title"),
            ("Credit", "fountain:credit", ""),
            ("Author", "fountain:author", "author"),
            ("Authors", "fountain:authors", "authors"),
            ("Source", "fountain:source", ""),
            ("Draft date", "fountain:draft_date", "date"),
            ("Contact", "fountain:contact", ""),
            ("Copyright", "fountain:copyright", ""),
            ("Notes", "fountain:notes", ""),
        ];

        let mut page = TitlePage {
            fields: Vec::new(),
            written: HashMap::new(),
            warnings,
        };
        if let Some(PropValue::List(entries)) = metadata.get(super::TITLE_PAGE) {
            for entry in entries {
                if let PropValue::Map(entry) = entry
                    && let Some(PropValue::String(key)) = entry.get("key")
                    && let Some(PropValue::String(value)) = entry.get("value")
                {
                    page.push(&super::metadata_key(key), key, value.clone());
                }
            }
        }

        for (key, own, generic) in FIELDS {
            for name in [own, generic] {
                if let Some(value) = metadata.get(name) {
                    page.add(name, key, value);
                }
            }
        }

        let mut others: Vec<_> = metadata
            .iter()
            .filter(|(name, _)| {
                ![
                    super::TITLE_PAGE,
                    super::LEADING_BLANK_LINES,
                    super::TRAILING_BLANK_LINES,
                ]
                .contains(&name.as_str())
                    && !FIELDS
                        .iter()
                        .any(|(_, own, generic)| name == own || name == generic)
            })
            .collect();
        others.sort_by_key(|(name, _)| *name);
        for (name, value) in others {
            let key = name
                .strip_prefix("fountain:")
                .unwrap_or(name)
                .replace('_', " ");
            // Another format's details, or a name that can't be a key.
            let is_key = !key.contains(['\n', '\r'])
                && scan::title_key(&format!("{key}:")).is_some_and(|(end, _)| end == key.len());
            if is_key {
                page.add(name, &key, value);
            } else {
                page.warn(name, "can't be a title page field; omitted");
            }
        }

        // Without a recognized key the fields would be read back as action.
        let recognized = |field: &TitleField| scan::is_title_line(&format!("{}:", field.key));
        if !page.fields.iter().any(|(_, field)| recognized(field)) {
            for (name, _) in std::mem::take(&mut page.fields) {
                page.warn(
                    &name,
                    "omitted, since no metadata has a key that identifies a title page",
                );
            }
        }
        page.fields.into_iter().map(|(_, field)| field).collect()
    }

    #[derive(Default)]
    struct Converter {
        blocks: Vec<Block>,
        warnings: Vec<FidelityWarning>,
        /// Node kinds and properties already warned about.
        lost_props: HashSet<(String, String)>,
    }

    impl Converter {
        fn warn(&mut self, node: &Node, message: &str) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedNode(kind.to_string()),
                format!("Fountain has no {kind}; {message}"),
            ));
        }

        /// Warn about the properties of a supported node that have no
        /// equivalent.
        fn check_props(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            let written: &[&str] = match kind {
                node::TEXT => &[prop::CONTENT],
                node::HEADING => &[prop::LEVEL],
                node::RAW_BLOCK | node::RAW_INLINE => &[prop::FORMAT, prop::CONTENT],
                node::PARAGRAPH if is_centered(node) => &[prop::STYLE_ALIGN],
                node::DOCUMENT
                | node::DIV
                | node::PARAGRAPH
                | node::HORIZONTAL_RULE
                | node::SPAN
                | node::STRONG
                | node::EMPHASIS
                | node::UNDERLINE
                | node::LINE_BREAK
                | node::SOFT_BREAK => &[],
                // The node itself gets a warning.
                _ => return,
            };
            let mut lost: Vec<_> = node
                .props
                .iter()
                .map(|(name, _)| name)
                .filter(|name| !name.starts_with("fountain:") && !written.contains(&name.as_str()))
                .collect();
            lost.sort();
            for name in lost {
                if self.lost_props.insert((kind.to_string(), name.clone())) {
                    self.warnings.push(FidelityWarning::new(
                        Severity::Minor,
                        WarningKind::UnsupportedProperty(name.clone()),
                        format!("Fountain has no equivalent of {name} on {kind}; omitted"),
                    ));
                }
            }
        }

        /// The content of an element that is a single line.
        fn line(&mut self, node: &Node, children: &[Node]) -> Vec<Inline> {
            let content = self.inlines(children);
            if content
                .iter()
                .any(|inline| matches!(inline, Inline::LineBreak { .. }))
            {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(node.kind.as_str().to_string()),
                    "line break in a single-line element written as a space",
                ));
            }
            content
        }

        /// The content before and after the closer.
        fn closed_line(&mut self, node: &Node) -> (Vec<Inline>, Vec<Inline>) {
            let (trailing, content): (Vec<_>, Vec<_>) =
                node.children.iter().cloned().partition(|child| {
                    child.props.get_str("fountain:type") == Some(super::TRAILING)
                });
            (self.line(node, &content), self.line(node, &trailing))
        }

        fn push(&mut self, node: &Node, kind: BlockKind) {
            let speech = matches!(
                kind,
                BlockKind::Dialogue { .. } | BlockKind::Parenthetical { .. }
            );
            let blank_lines = match node.props.get_int("fountain:blank_lines") {
                Some(n) => n.max(0) as usize,
                None => usize::from(!speech && !self.blocks.is_empty()),
            };
            self.blocks.push(Block {
                kind,
                blank_lines,
                span: Span::NONE,
            });
        }

        /// Text split into paragraphs, since an empty line ends an action.
        fn push_action(&mut self, node: &Node, content: Vec<Inline>, forced: bool) {
            let mut content = content.into_iter().peekable();
            let mut paragraph = Vec::new();
            let mut line_has_content = false;
            let mut first = true;
            loop {
                let next = content.next();
                let ends = match &next {
                    None => true,
                    Some(Inline::LineBreak { .. }) => {
                        let empty_next =
                            matches!(content.peek(), None | Some(Inline::LineBreak { .. }));
                        let ends = empty_next || !line_has_content;
                        line_has_content = false;
                        ends
                    }
                    Some(_) => {
                        line_has_content = true;
                        false
                    }
                };
                if !ends {
                    paragraph.extend(next);
                    continue;
                }
                if !paragraph.is_empty() || (first && forced && next.is_none()) {
                    let kind = BlockKind::Action {
                        content: std::mem::take(&mut paragraph),
                        forced: forced && first,
                    };
                    if first {
                        self.push(node, kind);
                    } else {
                        self.blocks.push(Block::new(kind));
                    }
                    first = false;
                }
                if next.is_none() {
                    return;
                }
            }
        }

        fn block(&mut self, node: &Node) {
            self.check_props(node);
            let forced = node.props.get_bool("fountain:forced").unwrap_or(false);
            let content_prop = || {
                node.props
                    .get_str(prop::CONTENT)
                    .unwrap_or_default()
                    .to_string()
            };
            match node.props.get_str("fountain:type").unwrap_or("") {
                "scene_heading" => return self.scene(node, forced),
                "action" => {
                    let content = self.inlines(&node.children);
                    return self.push_action(node, content, forced);
                }
                "character" => {
                    let (content, trailing) = self.closed_line(node);
                    let kind = BlockKind::Character {
                        content,
                        trailing,
                        forced,
                        dual: node.props.get_bool("fountain:dual").unwrap_or(false),
                    };
                    return self.push(node, kind);
                }
                "dialogue" => {
                    let content = self.inlines(&node.children);
                    return self.push(node, BlockKind::Dialogue { content });
                }
                "parenthetical" => {
                    let mut content = self.line(node, &node.children);
                    let text = plain_text(&content);
                    if !(text.starts_with('(') && text.ends_with(')')) {
                        content.insert(0, Inline::text("("));
                        content.push(Inline::text(")"));
                    }
                    return self.push(node, BlockKind::Parenthetical { content });
                }
                "transition" => {
                    let content = self.line(node, &node.children);
                    return self.push(node, BlockKind::Transition { content, forced });
                }
                "centered" => {
                    let (content, trailing) = self.closed_line(node);
                    return self.push(node, BlockKind::Centered { content, trailing });
                }
                "lyric" => {
                    let content = self.line(node, &node.children);
                    return self.push(node, BlockKind::Lyric { content });
                }
                "synopsis" => {
                    let content = self.line(node, &node.children);
                    return self.push(node, BlockKind::Synopsis { content });
                }
                "section" => return self.section(node),
                "note" => {
                    let text = plain_text(&self.inlines(&node.children));
                    return self.push(node, BlockKind::Note { text });
                }
                "boneyard" => {
                    let kind = BlockKind::Boneyard {
                        text: content_prop(),
                        same_line: node.props.get_bool("fountain:same_line").unwrap_or(false),
                    };
                    return self.push(node, kind);
                }
                _ => {}
            }

            match node.kind.as_str() {
                // The scene heading is what other formats' second heading level
                // becomes, as on the way in, if it can hold the text.
                node::HEADING if node.props.get_int(prop::LEVEL) == Some(2) => {
                    self.scene(node, false);
                }
                node::HEADING => self.section(node),
                node::PARAGRAPH if is_centered(node) => self.centered(node),
                node::PARAGRAPH => {
                    let content = self.inlines(&node.children);
                    self.push_action(node, content, false);
                }
                node::HORIZONTAL_RULE => {
                    let equals = node.props.get_int("fountain:equals").unwrap_or(3);
                    let equals = equals.max(3) as usize;
                    self.push(node, BlockKind::PageBreak { equals });
                }
                node::DOCUMENT | node::DIV => self.container(node),
                node::RAW_BLOCK if node.props.get_str(prop::FORMAT) != Some("fountain") => {
                    self.warn(node, "raw content of another format omitted");
                }
                _ if node.props.contains(prop::CONTENT) && !is_inline(node) => {
                    self.warn(node, "written as action");
                    let content = lines(&content_prop());
                    self.push_action(node, content, false);
                }
                _ => {
                    self.warn(node, "its contents are written as action");
                    self.container(node);
                }
            }
        }

        /// Children of a node without an equivalent. Runs of inline children
        /// become action.
        fn container(&mut self, node: &Node) {
            for run in node.children.chunk_by(|a, b| is_inline(a) && is_inline(b)) {
                if is_inline(&run[0]) {
                    let content = self.inlines(run);
                    self.push_action(&run[0], content, false);
                } else {
                    self.block(&run[0]);
                }
            }
        }

        /// Every line of centered text is an element of its own.
        fn centered(&mut self, node: &Node) {
            let content = self.inlines(&node.children);
            let is_break = |inline: &Inline| matches!(inline, Inline::LineBreak { .. });
            if content.iter().any(is_break) {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(node::PARAGRAPH.to_string()),
                    "centered paragraph written as one centered element per line",
                ));
            }
            for (i, line) in content.split(is_break).enumerate() {
                let kind = BlockKind::Centered {
                    content: line.to_vec(),
                    trailing: Vec::new(),
                };
                if i == 0 {
                    self.push(node, kind);
                } else {
                    self.blocks.push(Block::adjacent(kind));
                }
            }
        }

        fn scene(&mut self, node: &Node, forced: bool) {
            let (mut content, mut trailing) = self.closed_line(node);
            while let Some(Inline::Text { text, .. }) = content.first_mut() {
                *text = text.trim_start_matches([' ', '\t']).to_string();
                if !text.is_empty() {
                    break;
                }
                content.remove(0);
            }
            let number = node.props.get_str("fountain:scene_number");
            let fits = matches!(
                content.first(),
                Some(Inline::Text { text, .. }) if scan::can_force_scene(text)
            );
            if !fits {
                if node.props.get_str("fountain:type") == Some("scene_heading") {
                    let number = match number {
                        Some(number) => format!(", without its number {number}"),
                        None => String::new(),
                    };
                    self.warnings.push(FidelityWarning::new(
                        Severity::Minor,
                        WarningKind::Simplified("scene_heading".to_string()),
                        format!(
                            "a scene heading has to start with a letter or digit; written as a \
                             section{number}"
                        ),
                    ));
                }
                content.append(&mut trailing);
                return self.push_section(node, content);
            }
            let kind = BlockKind::SceneHeading {
                content,
                number: number.map(str::to_string),
                trailing,
                forced,
            };
            self.push(node, kind);
        }

        fn section(&mut self, node: &Node) {
            let content = self.line(node, &node.children);
            self.push_section(node, content);
        }

        fn push_section(&mut self, node: &Node, content: Vec<Inline>) {
            let level = node.props.get_int(prop::LEVEL).unwrap_or(1).max(1) as usize;
            self.push(node, BlockKind::Section { level, content });
        }

        fn inlines(&mut self, nodes: &[Node]) -> Vec<Inline> {
            let mut out = Vec::new();
            for node in nodes {
                self.inline(node, &mut out);
            }
            out
        }

        fn inline(&mut self, node: &Node, out: &mut Vec<Inline>) {
            self.check_props(node);
            let content = node.props.get_str(prop::CONTENT).unwrap_or_default();
            match node.kind.as_str() {
                node::TEXT => out.extend(lines(content)),
                node::LINE_BREAK => out.push(Inline::LineBreak { span: Span::NONE }),
                node::SOFT_BREAK => out.push(Inline::text(" ")),
                node::STRONG => self.styled(node, out, |content| Inline::Bold {
                    content,
                    span: Span::NONE,
                }),
                node::EMPHASIS => self.styled(node, out, |content| Inline::Italic {
                    content,
                    span: Span::NONE,
                }),
                node::UNDERLINE => self.styled(node, out, |content| Inline::Underline {
                    content,
                    span: Span::NONE,
                }),
                node::SPAN if node.props.get_str("fountain:type") == Some("note") => {
                    let text = plain_text(&self.inlines(&node.children));
                    out.push(Inline::Note {
                        text,
                        span: Span::NONE,
                    });
                }
                node::RAW_INLINE if node.props.get_str(prop::FORMAT) == Some("fountain") => {
                    out.push(Inline::Boneyard {
                        text: content.to_string(),
                        span: Span::NONE,
                    });
                }
                node::RAW_INLINE => self.warn(node, "raw content of another format omitted"),
                node::SPAN => out.extend(self.inlines(&node.children)),
                node::IMAGE => {
                    self.warn(node, "written as its alternative text");
                    out.extend(lines(node.props.get_str(prop::ALT).unwrap_or_default()));
                }
                _ => {
                    self.warn(node, "written as plain text");
                    out.extend(lines(content));
                    out.extend(self.inlines(&node.children));
                }
            }
        }

        /// Emphasis can't start or end with whitespace, or cross lines.
        fn styled(
            &mut self,
            node: &Node,
            out: &mut Vec<Inline>,
            style: impl Fn(Vec<Inline>) -> Inline,
        ) {
            let content = self.inlines(&node.children);
            for line in content.split_inclusive(|i| matches!(i, Inline::LineBreak { .. })) {
                let mut line = line.to_vec();
                let line_break = line.pop_if(|i| matches!(i, Inline::LineBreak { .. }));
                let mut before = None;
                if let Some(Inline::Text { text, .. }) = line.first_mut() {
                    let kept = text.trim_start_matches([' ', '\t']).len();
                    let rest = text.split_off(text.len() - kept);
                    before = Some(std::mem::replace(text, rest));
                }
                let mut after = None;
                if let Some(Inline::Text { text, .. }) = line.last_mut() {
                    let kept = text.trim_end_matches([' ', '\t']).len();
                    after = Some(text.split_off(kept));
                }
                line.retain(|i| !matches!(i, Inline::Text { text, .. } if text.is_empty()));
                let edge =
                    |text: Option<String>| text.filter(|text| !text.is_empty()).map(Inline::text);
                out.extend(edge(before));
                if !line.is_empty() {
                    out.push(style(line));
                }
                out.extend(edge(after));
                out.extend(line_break);
            }
        }
    }

    fn is_centered(node: &Node) -> bool {
        node.props.get_str(prop::STYLE_ALIGN) == Some("center")
            && matches!(node.props.get_str("fountain:type"), None | Some("centered"))
    }

    fn is_inline(node: &Node) -> bool {
        matches!(
            node.kind.as_str(),
            node::TEXT
                | node::EMPHASIS
                | node::STRONG
                | node::STRIKEOUT
                | node::UNDERLINE
                | node::SUBSCRIPT
                | node::SUPERSCRIPT
                | node::CODE
                | node::LINK
                | node::IMAGE
                | node::LINE_BREAK
                | node::SOFT_BREAK
                | node::SPAN
                | node::RAW_INLINE
                | node::FOOTNOTE_REF
                | node::SMALL_CAPS
                | node::ALL_CAPS
                | node::HIDDEN
                | node::QUOTED
                | node::CITE
        )
    }

    /// `text` with its newlines as line breaks.
    fn lines(text: &str) -> Vec<Inline> {
        let mut out = Vec::new();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                out.push(Inline::LineBreak { span: Span::NONE });
            }
            if !line.is_empty() {
                out.push(Inline::text(line));
            }
        }
        out
    }
}

const TITLE_PAGE: &str = "fountain:title_page";
const LEADING_BLANK_LINES: &str = "fountain:leading_blank_lines";
const TRAILING_BLANK_LINES: &str = "fountain:trailing_blank_lines";
/// `fountain:type` of the span with the notes after an element's closer.
const TRAILING: &str = "trailing";

/// The metadata property for a title page key: `fountain:draft_date` for
/// `Draft date`.
fn metadata_key(key: &str) -> String {
    format!("fountain:{}", key.to_lowercase().replace(' ', "_"))
}

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use rescribe_core::{Document, Node};

    fn emit(doc: &Document) -> String {
        String::from_utf8(super::emit(doc).unwrap().value).unwrap()
    }

    #[test]
    fn fountain_survives_the_document_model() {
        for input in [
            "Title:\n    _**BRICK**_\n    STEEL\nDraft date: 1/20/2012\n\nEXT. PATIO - DAY #1A#\n\n\nA *day*.\nSun.\n",
            "@McCLANE (O.S.) ^\n(beat)\nYippie [[ki]] /*yay*/!\n~la\n/*b*/~la\n\n> THE END < [[big]]/*x*/\n> TWO <\n\n> Fade.\n",
            "\n\nTitle: x\n\nINT. X #1# [[n]]\n\nCUT TO: [[n]]\n\nJOHN ^ [[n]]\nhi\n",
            "# Act\n= Synopsis\n[[ note ]]\n/* bone\n\nyard */\n=====\n\n!FORCED\n\n\n",
        ] {
            let doc = super::parse(input).unwrap().value;
            assert_eq!(emit(&doc), input);
        }
    }

    fn text(content: &str) -> Node {
        Node::new("text").prop("content", content)
    }

    fn document(children: impl IntoIterator<Item = Node>) -> Document {
        Document::new().with_content(Node::new("document").children(children))
    }

    /// The names in the unsupported-property warnings of writing `doc`.
    fn lost_props(doc: &Document) -> Vec<String> {
        let warnings = super::emit(doc).unwrap().warnings;
        warnings
            .into_iter()
            .filter_map(|warning| match warning.kind {
                rescribe_core::WarningKind::UnsupportedProperty(name) => Some(name),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn level_two_headings_stay_headings() {
        let heading =
            |children: Vec<Node>| Node::new("heading").prop("level", 2i64).children(children);
        for (children, expected) in [
            (vec![text("Foo")], ".Foo\n"),
            (vec![text(" INT. X")], "INT. X\n"),
            (vec![Node::new("strong").child(text("Foo"))], "## **Foo**\n"),
            (vec![text("\"Foo\"")], "## \"Foo\"\n"),
            (vec![text("(Foo)")], "## (Foo)\n"),
            (vec![], "## \n"),
        ] {
            let emitted = emit(&document([heading(children)]));
            assert_eq!(emitted, expected);
            let doc = super::parse(&emitted).unwrap().value;
            let node = &doc.content.children[0];
            assert_eq!(node.kind.as_str(), "heading");
            assert_eq!(node.props.get_int("level"), Some(2));
        }
    }

    #[test]
    fn scene_heading_that_fountain_cannot_express_is_warned_about() {
        let doc = document([Node::new("heading")
            .prop("level", 2i64)
            .prop("fountain:type", "scene_heading")
            .prop("fountain:scene_number", "7")
            .child(text("(Foo)"))]);
        let result = super::emit(&doc).unwrap();
        assert_eq!(result.value, b"## (Foo)\n");
        assert_eq!(result.warnings.len(), 1);
        assert!(matches!(
            &result.warnings[0].kind,
            rescribe_core::WarningKind::Simplified(what) if what == "scene_heading"
        ));
        assert!(result.warnings[0].message.contains("number 7"));
    }

    #[test]
    fn metadata_is_written_or_warned_about() {
        let mut metadata = rescribe_core::Properties::new();
        metadata.set("title", "X");
        metadata.set("lang", "en");
        metadata.set("pages", 3i64);
        metadata.set(
            "author",
            rescribe_core::PropValue::List(vec!["A".to_string().into(), "B".to_string().into()]),
        );
        metadata.set("tei:doctype", "x");
        let doc = document([]).with_metadata(metadata);
        assert_eq!(
            emit(&doc),
            "Title: X\nAuthor: A\n    B\nlang: en\npages: 3\n"
        );
        assert_eq!(lost_props(&doc), ["tei:doctype"]);

        let mut metadata = rescribe_core::Properties::new();
        metadata.set("language", "en");
        metadata.set("page-width", "21cm");
        let body = Node::new("paragraph").child(text("Hello."));
        let doc = document([body]).with_metadata(metadata);
        assert_eq!(emit(&doc), "Hello.\n");
        assert_eq!(lost_props(&doc), ["language", "page-width"]);
    }

    #[test]
    fn properties_are_written_or_warned_about() {
        let doc = document([
            Node::new("paragraph")
                .prop("style:align", "center")
                .child(text("a")),
            Node::new("paragraph").prop("style:align", "right").child(
                Node::new("span")
                    .prop("style:color", "red")
                    .child(text("b")),
            ),
        ]);
        assert_eq!(emit(&doc), "> a <\n\nb\n");
        assert_eq!(lost_props(&doc), ["style:align", "style:color"]);
    }

    #[test]
    fn whitespace_moves_out_of_emphasis() {
        let doc = Document::new().with_content(
            Node::new("document").child(
                Node::new("paragraph")
                    .child(Node::new("strong").child(Node::new("text").prop("content", "a ")))
                    .child(Node::new("text").prop("content", "b")),
            ),
        );
        assert_eq!(emit(&doc), "**a** b\n");
    }

    #[test]
    fn text_that_looks_like_a_cue_stays_action() {
        let doc = Document::new().with_content(
            Node::new("document")
                .child(
                    Node::new("paragraph").child(Node::new("text").prop("content", "HELLO\nthere")),
                )
                .child(Node::new("code_block").prop("content", "a\n\nb")),
        );
        assert_eq!(emit(&doc), "!HELLO\nthere\n\na\n\nb\n");
    }
}
