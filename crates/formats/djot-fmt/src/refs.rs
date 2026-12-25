//! Lookup of reference labels, which can only be done over a whole document.

use crate::ast::*;
use crate::inline::{normalize_label, plain_punct};
use std::collections::{HashMap, HashSet};

/// The targets that references in a document can name: its link definitions,
/// and its headings, which define implicit references to themselves.
#[derive(Debug, Default)]
pub struct References<'d> {
    definitions: HashMap<&'d str, &'d LinkDef>,
    /// Heading text to identifier.
    headings: HashMap<String, String>,
    /// Identifiers of all headings, in document order.
    heading_ids: Vec<String>,
}

impl<'d> References<'d> {
    pub fn new(doc: &'d DjotDoc) -> Self {
        let mut references = References::default();
        references.add_blocks(&doc.blocks, &mut Ids::default());
        references
    }

    fn add_blocks(&mut self, blocks: &'d [Block], ids: &mut Ids<'d>) {
        for block in blocks {
            self.add_block(block, ids);
        }
    }

    fn add_block(&mut self, block: &'d Block, ids: &mut Ids<'d>) {
        match block {
            Block::Paragraph { inlines, attr, .. } => {
                ids.take(attr);
                ids.take_inlines(inlines);
            }
            Block::Heading { inlines, attr, .. } => {
                ids.take(attr);
                ids.take_inlines(inlines);
                let mut text = String::new();
                plain_text(inlines, &mut text);
                let id = match &attr.id {
                    Some(id) => id.clone(),
                    None => ids.generate(&text),
                };
                self.headings
                    .entry(normalize_label(&text))
                    .or_insert_with(|| id.clone());
                self.heading_ids.push(id);
            }
            Block::Blockquote { blocks, attr, .. } | Block::Div { blocks, attr, .. } => {
                ids.take(attr);
                self.add_blocks(blocks, ids);
            }
            Block::List { items, attr, .. } => {
                ids.take(attr);
                for item in items {
                    self.add_blocks(&item.blocks, ids);
                }
            }
            Block::Table {
                caption,
                rows,
                attr,
                ..
            } => {
                ids.take(attr);
                for cell in rows.iter().flat_map(|row| &row.cells) {
                    ids.take_inlines(&cell.inlines);
                }
                ids.take_inlines(caption.as_deref().unwrap_or(&[]));
            }
            Block::DefinitionList { items, attr, .. } => {
                ids.take(attr);
                for item in items {
                    ids.take(&item.term_attr);
                    ids.take_inlines(&item.term);
                    self.add_blocks(&item.definitions, ids);
                }
            }
            Block::FootnoteDef(def) => {
                ids.take(&def.attr);
                self.add_blocks(&def.blocks, ids);
            }
            Block::LinkDef(def) => {
                ids.take(&def.attr);
                // As in the reference implementation, the last one counts.
                self.definitions.insert(&def.label, def);
            }
            Block::CodeBlock { attr, .. }
            | Block::RawBlock { attr, .. }
            | Block::ThematicBreak { attr, .. }
            | Block::Attributes { attr, .. } => ids.take(attr),
        }
    }

    pub fn definition(&self, label: &str) -> Option<&'d LinkDef> {
        self.definitions.get(label).copied()
    }

    /// Identifiers of all headings in document order: the explicit one, or
    /// one generated from the heading's text. As in djot.js, a generated one
    /// differs from all identifiers earlier in the document, but a later
    /// element can be given the same one.
    pub fn heading_ids(&self) -> &[String] {
        &self.heading_ids
    }

    /// The URL a link target stands for, or `None` for an undefined reference.
    pub fn resolve(&self, target: &LinkTarget) -> Option<String> {
        match target {
            LinkTarget::Url(url) => Some(url.clone()),
            LinkTarget::Reference(label) | LinkTarget::Collapsed(label) => self
                .definition(label)
                .map(|def| def.url.clone())
                .or_else(|| self.headings.get(label).map(|id| format!("#{id}"))),
        }
    }
}

/// Identifiers in use up to some point of the document.
#[derive(Default)]
struct Ids<'d> {
    explicit: HashSet<&'d str>,
    generated: HashSet<String>,
    /// The last number appended to each base.
    numbers: HashMap<String, u32>,
}

impl<'d> Ids<'d> {
    fn take(&mut self, attr: &'d Attr) {
        self.explicit.extend(attr.id.as_deref());
    }

    fn take_inlines(&mut self, inlines: &'d [Inline]) {
        for inline in inlines {
            match inline {
                Inline::Text { .. }
                | Inline::SoftBreak { .. }
                | Inline::HardBreak { .. }
                | Inline::NonBreakingSpace { .. }
                | Inline::SmartPunct { .. } => {}
                Inline::Emphasis { inlines, attr, .. }
                | Inline::Strong { inlines, attr, .. }
                | Inline::Delete { inlines, attr, .. }
                | Inline::Insert { inlines, attr, .. }
                | Inline::Highlight { inlines, attr, .. }
                | Inline::Subscript { inlines, attr, .. }
                | Inline::Superscript { inlines, attr, .. }
                | Inline::Quoted { inlines, attr, .. }
                | Inline::Link { inlines, attr, .. }
                | Inline::Image { inlines, attr, .. }
                | Inline::Span { inlines, attr, .. } => {
                    self.take(attr);
                    self.take_inlines(inlines);
                }
                Inline::Verbatim { attr, .. }
                | Inline::MathInline { attr, .. }
                | Inline::MathDisplay { attr, .. }
                | Inline::RawInline { attr, .. }
                | Inline::FootnoteRef { attr, .. }
                | Inline::Symbol { attr, .. }
                | Inline::Autolink { attr, .. }
                | Inline::Attributes { attr, .. } => self.take(attr),
            }
        }
    }

    fn generate(&mut self, text: &str) -> String {
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || "][~!@#$%^&*(){}`,.<>\\|=+/?".contains(c))
            .filter(|word| !word.is_empty())
            .collect();
        let mut id = words.join("-");
        let base = if id.is_empty() {
            "s".to_string()
        } else {
            id.clone()
        };
        // Lower numbers are known to be taken.
        let number = self.numbers.entry(base.clone()).or_insert(0);
        while id.is_empty() || self.explicit.contains(id.as_str()) || self.generated.contains(&id) {
            *number += 1;
            id = format!("{base}-{number}");
        }
        self.generated.insert(id.clone());
        id
    }
}

/// Append the text of `inlines`, without footnote references and symbols.
pub(crate) fn plain_text(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text { content, .. }
            | Inline::Verbatim { content, .. }
            | Inline::MathInline { content, .. }
            | Inline::MathDisplay { content, .. } => out.push_str(content),
            Inline::Autolink { url, .. } => out.push_str(url),
            Inline::SoftBreak { .. }
            | Inline::HardBreak { .. }
            | Inline::NonBreakingSpace { .. } => out.push(' '),
            Inline::SmartPunct { kind, .. } => out.push_str(plain_punct(*kind)),
            Inline::Emphasis { inlines, .. }
            | Inline::Strong { inlines, .. }
            | Inline::Delete { inlines, .. }
            | Inline::Insert { inlines, .. }
            | Inline::Highlight { inlines, .. }
            | Inline::Subscript { inlines, .. }
            | Inline::Superscript { inlines, .. }
            | Inline::Link { inlines, .. }
            | Inline::Image { inlines, .. }
            | Inline::Span { inlines, .. } => plain_text(inlines, out),
            Inline::Quoted { kind, inlines, .. } => {
                let mark = match kind {
                    QuoteKind::Single => '\'',
                    QuoteKind::Double => '"',
                };
                out.push(mark);
                plain_text(inlines, out);
                out.push(mark);
            }
            Inline::RawInline { .. }
            | Inline::FootnoteRef { .. }
            | Inline::Symbol { .. }
            | Inline::Attributes { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::*;

    #[test]
    fn headings_define_references() {
        let (doc, _) = parse_str("# Intro[^1]\n\n# Intro\n\n[Intro][]\n\n[a]: u\n");
        let references = References::new(&doc);
        assert_eq!(references.heading_ids(), ["Intro", "Intro-1"]);
        let resolve = |target| references.resolve(&target);
        assert_eq!(
            resolve(LinkTarget::Collapsed("Intro".into())).as_deref(),
            Some("#Intro")
        );
        assert_eq!(
            resolve(LinkTarget::Reference("a".into())).as_deref(),
            Some("u")
        );
        assert_eq!(resolve(LinkTarget::Reference("b".into())), None);
    }

    #[test]
    fn generated_identifiers_avoid_earlier_ones() {
        for (input, ids) in [
            ("{#A}\npara\n\n# A\n", &["A-1"][..]),
            ("[x]{#A}\n\n# A\n", &["A-1"]),
            ("# A [x]{#A}\n\n# A x\n", &["A-x", "A-x-1"]),
            ("# A\n\n# A\n\n{#A}\n# B\n", &["A", "A-1", "A"]),
            ("# \n\n# s\n", &["s-1", "s"]),
        ] {
            let (doc, _) = parse_str(input);
            assert_eq!(References::new(&doc).heading_ids(), ids, "{input:?}");
        }
    }
}
