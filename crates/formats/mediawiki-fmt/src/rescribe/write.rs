use std::collections::{HashMap, HashSet};

use crate::ast::{
    Block, DefinitionItem, DefinitionKind, HtmlTag, Inline, LinkKind, ListItem, MediawikiDoc, Span,
    TableCaption, TableCell, TableRow,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, FidelityWarning, Node, Severity, WarningKind,
};
use rescribe_std::{node, prop};

const NO: Span = Span::NONE;

/// Emit a document as MediaWiki markup.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut w = Emitter::default();
    w.collect_notes(&doc.content, false);
    if !doc.metadata.is_empty() {
        w.lost("metadata", "MediaWiki markup has no document metadata");
    }
    if !doc.resources.is_empty() {
        w.lost(
            "resources",
            "embedded files cannot be part of wikitext; upload them to the wiki",
        );
    }
    let blocks = w.blocks(&doc.content.children);
    let ast = MediawikiDoc { blocks, span: NO };
    Ok(ConversionResult::with_warnings(
        crate::emit::emit(&ast),
        w.warnings,
    ))
}

#[derive(Default)]
struct Emitter<'d> {
    warnings: Vec<FidelityWarning>,
    /// Footnotes defined away from their references, by label.
    notes: HashMap<&'d str, &'d Node>,
    referenced: HashSet<&'d str>,
    /// Labels whose content has been written.
    written: HashSet<&'d str>,
}

fn string(n: &Node, key: &str) -> String {
    n.props.get_str(key).unwrap_or("").to_string()
}

fn flag(n: &Node, key: &str) -> bool {
    n.props.get_bool(key).unwrap_or(false)
}

fn tag(n: &Node, default: &str) -> HtmlTag<'static> {
    HtmlTag {
        name: n
            .props
            .get_str("html:tag")
            .unwrap_or(default)
            .to_string()
            .into(),
        attrs: attrs(n).into(),
    }
}

/// The raw attributes if the node came from wikitext or HTML, else the ones
/// the IR models.
fn attrs(n: &Node) -> String {
    for key in ["html:attrs", "mediawiki:attrs"] {
        if let Some(raw) = n.props.get_str(key) {
            return raw.to_string();
        }
    }
    let mut out = Vec::new();
    for (key, name) in [(prop::ID, "id"), (prop::CLASSES, "class")] {
        if let Some(v) = n.props.get_str(key).filter(|v| !v.is_empty()) {
            let v = v.replace('&', "&amp;").replace('"', "&quot;");
            out.push(format!("{name}=\"{v}\""));
        }
    }
    for key in [prop::COLSPAN, prop::ROWSPAN] {
        if let Some(v) = n.props.get_int(key).filter(|&v| v > 1) {
            out.push(format!("{key}=\"{v}\""));
        }
    }
    out.join(" ")
}

fn is_inline(n: &Node) -> bool {
    matches!(
        n.kind.as_str(),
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
            | "math_inline"
    )
}

/// Whether the writer has a place for a property, so it isn't lost.
fn keeps(n: &Node, key: &str) -> bool {
    if key.starts_with("mediawiki:") || matches!(key, "html:tag" | "html:attrs") {
        return true;
    }
    let kind = n.kind.as_str();
    match key {
        prop::CONTENT | "math:source" => true,
        prop::LEVEL => kind == node::HEADING,
        // The nesting markers give no choice of spacing.
        prop::TIGHT => flag(n, prop::TIGHT),
        prop::ORDERED => kind == node::LIST,
        prop::LANGUAGE => kind == node::CODE_BLOCK,
        prop::URL => matches!(kind, node::LINK | node::IMAGE),
        prop::ALT => kind == node::IMAGE,
        prop::FORMAT => matches!(kind, node::RAW_BLOCK | node::RAW_INLINE),
        prop::LABEL => matches!(kind, node::FOOTNOTE_REF | node::FOOTNOTE_DEF),
        prop::QUOTE_TYPE => kind == node::QUOTED,
        prop::COLSPAN | prop::ROWSPAN => matches!(kind, node::TABLE_CELL | node::TABLE_HEADER),
        prop::ID | prop::CLASSES => {
            n.props.get_str("html:tag").is_some()
                || match kind {
                    node::CODE_BLOCK => n.props.get_str(prop::LANGUAGE).is_none(),
                    _ => matches!(
                        kind,
                        node::DIV
                            | node::SPAN
                            | node::BLOCKQUOTE
                            | node::TABLE
                            | node::CAPTION
                            | node::TABLE_ROW
                            | node::TABLE_CELL
                            | node::TABLE_HEADER
                            | node::STRIKEOUT
                            | node::UNDERLINE
                            | node::SUBSCRIPT
                            | node::SUPERSCRIPT
                            | node::CODE
                            | node::LINE_BREAK
                    ),
                }
        }
        _ => false,
    }
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph { inlines, span: NO }
}

fn html(tag: HtmlTag<'static>, children: Vec<Inline>) -> Inline {
    Inline::Html {
        tag,
        children,
        span: NO,
    }
}

impl<'d> Emitter<'d> {
    fn lost(&mut self, what: &str, message: &str) {
        let kind = WarningKind::FeatureLost(what.to_string());
        self.warnings
            .push(FidelityWarning::new(Severity::Major, kind, message));
    }

    /// Warn about each property of `n` the output has no place for.
    fn check_props(&mut self, n: &Node) {
        let mut lost: Vec<&String> = n
            .props
            .iter()
            .filter(|(key, _)| !keeps(n, key))
            .map(|(key, _)| key)
            .filter(|key| n.props.get_str(key) != Some(""))
            .collect();
        lost.sort_unstable();
        for key in lost {
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::UnsupportedProperty(key.clone()),
                format!("wikitext has no place for `{key}` on `{}`", n.kind.as_str()),
            ));
        }
    }

    fn collect_notes(&mut self, n: &'d Node, in_line: bool) {
        for c in &n.children {
            let label = c.props.get_str(prop::LABEL).unwrap_or("");
            match c.kind.as_str() {
                node::FOOTNOTE_DEF if !in_line && !label.is_empty() => {
                    self.notes.insert(label, c);
                }
                node::FOOTNOTE_REF => {
                    self.referenced.insert(label);
                }
                _ => {}
            }
            let holds_inlines = matches!(n.kind.as_str(), node::PARAGRAPH | node::HEADING);
            self.collect_notes(c, in_line || holds_inlines || is_inline(c));
        }
    }

    /// Translate block children, gathering loose inlines into paragraphs.
    fn blocks(&mut self, nodes: &'d [Node]) -> Vec<Block> {
        let mut out = Vec::new();
        let mut loose = Vec::new();
        for n in nodes {
            let label = n.props.get_str(prop::LABEL).unwrap_or("");
            if n.kind.as_str() == node::FOOTNOTE_DEF && self.referenced.contains(label) {
                continue;
            }
            if is_inline(n) || n.kind.as_str() == node::FOOTNOTE_DEF {
                self.inline(n, &mut loose);
                continue;
            }
            if !loose.is_empty() {
                out.push(paragraph(std::mem::take(&mut loose)));
            }
            self.block(n, &mut out);
        }
        if !loose.is_empty() {
            out.push(paragraph(loose));
        }
        out
    }

    fn block(&mut self, n: &'d Node, out: &mut Vec<Block>) {
        self.check_props(n);
        let html_tag = n.props.get_str("html:tag");
        if html_tag.is_some_and(|t| !matches!(t, "pre" | "hr")) {
            out.push(Block::HtmlBlock {
                tag: tag(n, "div"),
                children: self.blocks(&n.children),
                span: NO,
            });
            return;
        }
        let translated = match n.kind.as_str() {
            node::PARAGRAPH => paragraph(self.inlines(&n.children)),
            node::HEADING => Block::Heading {
                level: n.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6) as u8,
                inlines: self.inlines(&n.children),
                span: NO,
            },
            node::CODE_BLOCK => self.code_block(n),
            node::LIST => {
                let mut items = Vec::new();
                for item in &n.children {
                    let blocks = if item.kind.as_str() == node::LIST_ITEM {
                        self.check_props(item);
                        self.blocks(&item.children)
                    } else {
                        self.blocks(std::slice::from_ref(item))
                    };
                    items.push(ListItem { blocks, span: NO });
                }
                Block::List {
                    ordered: flag(n, prop::ORDERED),
                    items,
                    span: NO,
                }
            }
            node::DEFINITION_LIST => {
                let mut items = Vec::new();
                for item in &n.children {
                    if flag(item, "mediawiki:implicit") {
                        continue;
                    }
                    self.check_props(item);
                    let kind = if item.kind.as_str() == node::DEFINITION_TERM {
                        DefinitionKind::Term
                    } else {
                        DefinitionKind::Description {
                            same_line: flag(item, "mediawiki:same-line"),
                        }
                    };
                    items.push(DefinitionItem {
                        kind,
                        blocks: self.blocks(&item.children),
                        span: NO,
                    });
                }
                Block::DefinitionList { items, span: NO }
            }
            node::BLOCKQUOTE => Block::Blockquote {
                attrs: attrs(n),
                children: self.blocks(&n.children),
                span: NO,
            },
            node::HORIZONTAL_RULE => Block::HorizontalRule {
                tag: html_tag.map(|_| tag(n, "hr")),
                span: NO,
            },
            node::TABLE => self.table(n),
            node::DIV if attrs(n).is_empty() => {
                out.extend(self.blocks(&n.children));
                return;
            }
            node::DIV => Block::HtmlBlock {
                tag: tag(n, "div"),
                children: self.blocks(&n.children),
                span: NO,
            },
            node::RAW_BLOCK if n.props.get_str(prop::FORMAT) == Some("mediawiki") => {
                Block::RawBlock {
                    content: string(n, prop::CONTENT),
                    span: NO,
                }
            }
            node::RAW_BLOCK => {
                self.lost(node::RAW_BLOCK, "raw block for another format is dropped");
                return;
            }
            "math_display" => paragraph(vec![Inline::MathInline {
                attrs: "display=\"block\"".into(),
                source: string(n, "math:source"),
                span: NO,
            }]),
            node::DOCUMENT | node::FIGURE | node::CAPTION | node::LIST_ITEM => {
                out.extend(self.blocks(&n.children));
                return;
            }
            kind => {
                self.lost(kind, "unsupported block; only its content is kept");
                if n.children.is_empty() && !string(n, prop::CONTENT).is_empty() {
                    out.push(paragraph(vec![Inline::text(string(n, prop::CONTENT))]));
                }
                out.extend(self.blocks(&n.children));
                return;
            }
        };
        out.push(translated);
    }

    fn code_block(&mut self, n: &Node) -> Block {
        let content = string(n, prop::CONTENT);
        if let Some(raw) = n.props.get_str("mediawiki:raw") {
            return Block::RawBlock {
                content: raw.to_string(),
                span: NO,
            };
        }
        let name = n
            .props
            .get_str("mediawiki:tag")
            .unwrap_or("syntaxhighlight");
        let language = n.props.get_str(prop::LANGUAGE);
        // The tag has no way to escape its own closer.
        if content.to_ascii_lowercase().contains(&format!("</{name}")) {
            if language.is_some() {
                self.lost(
                    prop::LANGUAGE,
                    "code that contains its own closing tag is written as <pre>",
                );
            }
            return Block::PreBlock {
                attrs: String::new(),
                content,
                span: NO,
            };
        }
        if let Some(language) = language {
            return Block::CodeBlock {
                tag: n
                    .props
                    .get_str("mediawiki:tag")
                    .unwrap_or("syntaxhighlight")
                    .to_string(),
                language: Some(language.to_string()),
                attrs: string(n, "mediawiki:attrs"),
                content,
                span: NO,
            };
        }
        // A line without text would end the preformatted text.
        let fits = content.lines().all(|l| !l.trim().is_empty());
        if flag(n, "mediawiki:preformatted") && fits {
            let mut inlines = Vec::new();
            for (i, line) in content.lines().enumerate() {
                if i > 0 {
                    inlines.push(Inline::SoftBreak { span: NO });
                }
                inlines.push(Inline::text(line));
            }
            return Block::Preformatted { inlines, span: NO };
        }
        if n.props.get_str("mediawiki:attrs").is_some()
            || n.props.get_str("mediawiki:tag").is_some()
        {
            return Block::CodeBlock {
                tag: n
                    .props
                    .get_str("mediawiki:tag")
                    .unwrap_or("syntaxhighlight")
                    .to_string(),
                language: None,
                attrs: string(n, "mediawiki:attrs"),
                content,
                span: NO,
            };
        }
        Block::PreBlock {
            attrs: attrs(n),
            content,
            span: NO,
        }
    }

    fn table(&mut self, n: &'d Node) -> Block {
        let mut captions = Vec::new();
        let mut rows = Vec::new();
        for child in &n.children {
            match child.kind.as_str() {
                node::CAPTION => {
                    self.check_props(child);
                    captions.push(TableCaption {
                        attrs: attrs(child),
                        inlines: self.inlines(&child.children),
                        row: rows.len(),
                        span: NO,
                    });
                }
                node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                    self.check_props(child);
                    for row in &child.children {
                        let header = child.kind.as_str() == node::TABLE_HEAD;
                        rows.push(self.row(row, header, rows.len()));
                    }
                }
                _ => rows.push(self.row(child, false, rows.len())),
            }
        }
        Block::Table {
            attrs: attrs(n),
            captions,
            rows,
            span: NO,
        }
    }

    fn row(&mut self, row: &'d Node, header: bool, index: usize) -> TableRow {
        self.check_props(row);
        let mut cells = Vec::new();
        for cell in &row.children {
            self.check_props(cell);
            cells.push(TableCell {
                is_header: header || cell.kind.as_str() == node::TABLE_HEADER,
                same_line: flag(cell, "mediawiki:same-line"),
                attrs: attrs(cell),
                blocks: self.blocks(&cell.children),
                span: NO,
            });
        }
        TableRow {
            marker: row
                .props
                .get_bool("mediawiki:row-marker")
                .unwrap_or(index > 0),
            attrs: attrs(row),
            cells,
            span: NO,
        }
    }

    /// Translate inline children. Blocks among them contribute their content.
    fn inlines(&mut self, nodes: &'d [Node]) -> Vec<Inline> {
        let mut out = Vec::new();
        for n in nodes {
            self.inline(n, &mut out);
        }
        out
    }

    fn inline(&mut self, n: &'d Node, out: &mut Vec<Inline>) {
        self.check_props(n);
        let html_tag = n.props.get_str("html:tag").map(|_| tag(n, ""));
        if let Some(raw) = n.props.get_str("mediawiki:raw") {
            out.push(Inline::RawInline {
                content: raw.to_string(),
                span: NO,
            });
            return;
        }
        let content = string(n, prop::CONTENT);
        let translated = match n.kind.as_str() {
            node::TEXT if flag(n, "mediawiki:nowiki") => Inline::Nowiki { content, span: NO },
            node::TEXT => Inline::text(content),
            node::STRONG => Inline::Bold {
                tag: html_tag,
                children: self.inlines(&n.children),
                span: NO,
            },
            node::EMPHASIS => Inline::Italic {
                tag: html_tag,
                children: self.inlines(&n.children),
                span: NO,
            },
            node::STRIKEOUT => Inline::Strikeout {
                tag: tag(n, "s"),
                children: self.inlines(&n.children),
                span: NO,
            },
            node::UNDERLINE => Inline::Underline {
                attrs: attrs(n),
                children: self.inlines(&n.children),
                span: NO,
            },
            node::SUBSCRIPT => Inline::Subscript {
                attrs: attrs(n),
                children: self.inlines(&n.children),
                span: NO,
            },
            node::SUPERSCRIPT => Inline::Superscript {
                attrs: attrs(n),
                children: self.inlines(&n.children),
                span: NO,
            },
            node::CODE => Inline::Code {
                tag: tag(n, "code"),
                children: vec![Inline::text(content)],
                span: NO,
            },
            node::LINK => self.link(n),
            node::IMAGE => self.image(n),
            node::LINE_BREAK => Inline::LineBreak {
                attrs: attrs(n),
                span: NO,
            },
            node::SOFT_BREAK => Inline::SoftBreak { span: NO },
            node::SPAN if html_tag.is_none() && attrs(n).is_empty() => {
                out.extend(self.inlines(&n.children));
                return;
            }
            node::SPAN => html(tag(n, "span"), self.inlines(&n.children)),
            node::SMALL_CAPS | node::ALL_CAPS | node::HIDDEN => {
                let style = match n.kind.as_str() {
                    node::SMALL_CAPS => "style=\"font-variant: small-caps\"",
                    node::ALL_CAPS => "style=\"text-transform: uppercase\"",
                    _ => "style=\"display: none\"",
                };
                let tag = HtmlTag {
                    name: "span".into(),
                    attrs: style.into(),
                };
                html(tag, self.inlines(&n.children))
            }
            node::QUOTED => {
                let single = n.props.get_str(prop::QUOTE_TYPE) == Some("single");
                let (open, close) = if single {
                    ("‘", "’")
                } else {
                    ("“", "”")
                };
                out.push(Inline::text(open));
                out.extend(self.inlines(&n.children));
                Inline::text(close)
            }
            node::RAW_INLINE if n.props.get_str(prop::FORMAT) == Some("mediawiki") => {
                Inline::RawInline { content, span: NO }
            }
            node::RAW_INLINE => {
                self.lost(node::RAW_INLINE, "raw inline for another format is dropped");
                return;
            }
            "math_inline" => Inline::MathInline {
                attrs: string(n, "mediawiki:attrs"),
                source: string(n, "math:source"),
                span: NO,
            },
            node::FOOTNOTE_DEF => Inline::FootnoteRef {
                label: string(n, prop::LABEL),
                attrs: string(n, "mediawiki:attrs"),
                content: Some(self.note(n)),
                span: NO,
            },
            node::FOOTNOTE_REF => {
                let label = n.props.get_str(prop::LABEL).unwrap_or("");
                let first = self.written.insert(label);
                let content = match self.notes.get(label).copied() {
                    Some(def) if first => Some(self.note(def)),
                    _ => None,
                };
                Inline::FootnoteRef {
                    label: label.to_string(),
                    attrs: string(n, "mediawiki:attrs"),
                    content,
                    span: NO,
                }
            }
            node::CITE => {
                self.lost(
                    node::CITE,
                    "citation data is dropped; only its text is kept",
                );
                out.extend(self.inlines(&n.children));
                return;
            }
            node::PARAGRAPH => {
                out.extend(self.inlines(&n.children));
                return;
            }
            kind => {
                self.lost(kind, "unsupported inside a line; only its content is kept");
                if !content.is_empty() {
                    out.push(Inline::text(content));
                }
                out.extend(self.inlines(&n.children));
                return;
            }
        };
        out.push(translated);
    }

    /// Footnote content: a blank line separates its paragraphs.
    fn note(&mut self, def: &'d Node) -> Vec<Inline> {
        let mut out = Vec::new();
        for (i, block) in def.children.iter().enumerate() {
            if i > 0 && !is_inline(block) {
                out.push(Inline::SoftBreak { span: NO });
                out.push(Inline::SoftBreak { span: NO });
            }
            self.inline(block, &mut out);
        }
        out
    }

    fn link(&mut self, n: &'d Node) -> Inline {
        let url = string(n, prop::URL);
        let mut children = self.inlines(&n.children);
        let trail = string(n, "mediawiki:trail");
        if !trail.is_empty() {
            children.pop();
        }
        let raw_target = n.props.get_str("mediawiki:target");
        let same_text = matches!(&children[..], [Inline::Text { text, .. }] if *text == url);
        if flag(n, "mediawiki:implicit") || (same_text && raw_target.is_none()) {
            children.clear();
        }
        let kind = if raw_target.is_some() {
            LinkKind::Internal
        } else if flag(n, "mediawiki:bare") || (children.is_empty() && same_text) {
            LinkKind::Bare
        } else {
            LinkKind::External
        };
        Inline::Link {
            kind,
            target: raw_target.map_or(url, str::to_string),
            children,
            trail,
            span: NO,
        }
    }

    fn image(&mut self, n: &'d Node) -> Inline {
        let url = string(n, prop::URL);
        let (namespace, target) = n
            .props
            .get_str("mediawiki:target")
            .and_then(|t| t.split_once(':'))
            .unwrap_or(("File", &url));
        let options: Vec<String> = n
            .props
            .get_str("mediawiki:options")
            .map(|o| o.split('|').map(str::to_string).collect())
            .unwrap_or_default();
        let has_alt_option = options.iter().any(|o| o.trim().starts_with("alt="));
        let mut caption = self.inlines(&n.children);
        let alt = string(n, prop::ALT);
        if caption.is_empty() && !alt.is_empty() && !has_alt_option {
            caption.push(Inline::text(alt));
        }
        Inline::Image {
            namespace: namespace.to_string(),
            target: target.to_string(),
            options,
            caption,
            span: NO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_std::builder::doc;

    fn out(document: &Document) -> String {
        String::from_utf8(emit(document).unwrap().value).unwrap()
    }

    #[test]
    fn heading_and_emphasis() {
        let d = doc(|d| {
            d.heading(2, |i| i.text("Title"))
                .para(|i| i.strong(|i| i.text("bold")).em(|i| i.text("italic")))
        });
        assert_eq!(out(&d), "== Title ==\n\n'''bold'''''italic''\n");
    }

    #[test]
    fn list() {
        let d = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
        assert_eq!(out(&d), "* one\n* two\n");
    }

    #[test]
    fn link() {
        let d = doc(|d| d.para(|i| i.link("https://example.com", |i| i.text("Example"))));
        assert_eq!(out(&d), "[https://example.com Example]\n");
    }

    #[test]
    fn lost_properties_are_reported() {
        let mut d = doc(|d| d.para(|i| i.text("x")));
        d.content.children[0].props.set(prop::STYLE_ALIGN, "center");
        let result = emit(&d).unwrap();
        assert!(matches!(
            &result.warnings[..],
            [w] if matches!(&w.kind, WarningKind::UnsupportedProperty(p) if p == prop::STYLE_ALIGN)
        ));
    }

    #[test]
    fn hidden_text_stays_hidden() {
        let mut d = doc(|d| d.para(|i| i.text("x")));
        let hidden =
            Node::new(node::HIDDEN).children(std::mem::take(&mut d.content.children[0].children));
        d.content.children[0].children = vec![hidden];
        assert_eq!(out(&d), "<span style=\"display: none\">x</span>\n");
    }

    #[test]
    fn markup_characters_in_text_are_escaped() {
        let d = doc(|d| d.para(|i| i.text("* [[not]] a ''link''")));
        let (ast, _) = crate::parse_str(&out(&d));
        assert_eq!(
            ast.strip_spans().blocks,
            [paragraph(vec![Inline::text("* [[not]] a ''link''")])]
        );
    }
}
