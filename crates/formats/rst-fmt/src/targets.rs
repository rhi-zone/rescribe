//! Resolving references against the targets of a document.

use crate::ast::*;
use std::collections::HashMap;

/// The hyperlink targets and substitutions of a document, by name.
///
/// Explicit targets take precedence over embedded URLs and inline targets, and
/// those over section titles, footnotes and citations.
pub struct Targets<'d> {
    named: HashMap<String, (Rank, Destination<'d>)>,
    anonymous: Vec<Destination<'d>>,
    substitutions: HashMap<String, &'d [Block<'d>]>,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Rank {
    Implicit,
    Inline,
    Explicit,
}

#[derive(Clone)]
enum Destination<'d> {
    Url(&'d str),
    /// The name of another target.
    Alias(&'d str),
    /// A place in the document.
    Fragment(String),
}

/// Reference names compare without regard to case and runs of whitespace.
pub fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for word in name.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().flat_map(char::to_lowercase));
    }
    out
}

/// An identifier for a name: alphanumeric runs joined by hyphens.
pub fn identifier(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(out.trim_end_matches('-').len());
    out
}

/// The text of inline content, without markup.
pub fn plain_text(inlines: &[Inline<'_>]) -> String {
    fn add(inlines: &[Inline<'_>], out: &mut String) {
        for i in inlines {
            match i {
                Inline::Text(s, _) | Inline::Code(s, _) | Inline::InlineTarget(s, _) => {
                    out.push_str(s)
                }
                Inline::SoftBreak(_) => out.push(' '),
                Inline::RawRole { content, .. } => out.push_str(content),
                Inline::SubstitutionRef { name, .. } => out.push_str(name),
                Inline::FootnoteRef { .. } | Inline::CitationRef { .. } => {}
                Inline::Emphasis(c, _)
                | Inline::Strong(c, _)
                | Inline::Role { children: c, .. }
                | Inline::Link { children: c, .. }
                | Inline::Reference { children: c, .. } => add(c, out),
            }
        }
    }
    let mut out = String::new();
    add(inlines, &mut out);
    out
}

impl<'d> Targets<'d> {
    pub fn new(doc: &'d RstDoc<'d>) -> Self {
        let mut targets = Targets {
            named: HashMap::new(),
            anonymous: Vec::new(),
            substitutions: HashMap::new(),
        };
        // Targets directly before another target share its destination.
        let mut waiting: Vec<&'d str> = Vec::new();
        let mut stack = vec![doc.blocks.iter()];
        while let Some(blocks) = stack.last_mut() {
            let Some(block) = blocks.next() else {
                stack.pop();
                continue;
            };
            if let Block::Target(t) = block {
                if t.url.is_empty() && !t.name.is_empty() {
                    waiting.push(&t.name);
                    continue;
                }
                let to = if t.indirect {
                    Destination::Alias(&t.url)
                } else {
                    Destination::Url(&t.url)
                };
                for name in waiting.drain(..) {
                    targets.define(name, Rank::Explicit, to.clone());
                }
                if t.name.is_empty() {
                    targets.anonymous.push(to);
                } else {
                    targets.define(&t.name, Rank::Explicit, to);
                }
                continue;
            }
            targets.internal(&mut waiting);
            match block {
                Block::Heading { inlines, .. } => {
                    targets.implicit(&plain_text(inlines));
                    targets.inlines(inlines);
                }
                Block::Paragraph { inlines, .. } | Block::Attribution { inlines, .. } => {
                    targets.inlines(inlines);
                }
                Block::FootnoteDef {
                    label, children, ..
                }
                | Block::CitationDef {
                    label, children, ..
                } => {
                    targets.implicit(label.trim_start_matches('#'));
                    stack.push(children.iter());
                }
                Block::SubstitutionDef { name, children, .. } => {
                    let name = normalize_name(name);
                    targets.substitutions.entry(name).or_insert(children);
                }
                Block::Blockquote { children, .. } => {
                    stack.push(children.iter());
                }
                Block::Directive {
                    title, children, ..
                } => {
                    targets.inlines(title);
                    stack.push(children.iter());
                }
                Block::List { items, .. } => {
                    stack.extend(items.iter().rev().map(|i| i.children.iter()));
                }
                Block::DefinitionList { items, .. } => {
                    for i in items {
                        targets.inlines(&i.term);
                    }
                    stack.extend(items.iter().rev().map(|i| i.children.iter()));
                }
                Block::FieldList { fields, .. } => {
                    stack.extend(fields.iter().rev().map(|i| i.children.iter()));
                }
                Block::OptionList { items, .. } => {
                    stack.extend(items.iter().rev().map(|i| i.children.iter()));
                }
                Block::LineBlock { lines, .. } => {
                    for l in lines {
                        targets.inlines(&l.inlines);
                    }
                }
                Block::Table { rows, .. } => {
                    let cells = rows.iter().flat_map(|r| &r.cells);
                    stack.extend(cells.rev().map(|c| c.children.iter()));
                }
                Block::ParsedLiteral { inlines, .. } => targets.inlines(inlines),
                Block::Target(_)
                | Block::HorizontalRule { .. }
                | Block::LiteralBlock { .. }
                | Block::LiteralDirective { .. }
                | Block::Comment { .. } => {}
            }
        }
        targets.internal(&mut waiting);
        targets
    }

    fn internal(&mut self, waiting: &mut Vec<&'d str>) {
        for name in waiting.drain(..) {
            let to = Destination::Fragment(identifier(name));
            self.define(name, Rank::Explicit, to);
        }
    }

    fn implicit(&mut self, name: &str) {
        let to = Destination::Fragment(identifier(name));
        self.define(name, Rank::Implicit, to);
    }

    fn define(&mut self, name: &str, rank: Rank, to: Destination<'d>) {
        let name = normalize_name(name);
        if self.named.get(&name).is_none_or(|(r, _)| *r < rank) {
            self.named.insert(name, (rank, to));
        }
    }

    fn inlines(&mut self, inlines: &'d [Inline<'d>]) {
        for i in inlines {
            match i {
                Inline::Link {
                    url,
                    kind: LinkKind::Embedded,
                    children,
                    ..
                } => self.define(&plain_text(children), Rank::Inline, Destination::Url(url)),
                Inline::Reference {
                    name,
                    kind: RefKind::Alias,
                    children,
                    ..
                } => self.define(
                    &plain_text(children),
                    Rank::Inline,
                    Destination::Alias(name),
                ),
                Inline::InlineTarget(name, _) => {
                    let to = Destination::Fragment(identifier(name));
                    self.define(name, Rank::Inline, to);
                }
                _ => {}
            }
        }
    }

    /// The URL, or `#fragment`, that `name` refers to.
    pub fn resolve(&self, name: &str) -> Option<String> {
        let mut to = &self.named.get(&normalize_name(name))?.1;
        // An alias chain longer than the table must be a cycle.
        for _ in 0..=self.named.len() {
            match to {
                Destination::Url(url) => return Some(url.to_string()),
                Destination::Fragment(id) => return Some(format!("#{id}")),
                Destination::Alias(name) => to = &self.named.get(&normalize_name(name))?.1,
            }
        }
        None
    }

    /// The content of the definition of `|name|`.
    pub fn substitution(&self, name: &str) -> Option<&'d [Block<'d>]> {
        self.substitutions.get(&normalize_name(name)).copied()
    }

    /// What the `n`th anonymous reference of the document refers to.
    pub fn resolve_anonymous(&self, n: usize) -> Option<String> {
        match self.anonymous.get(n)? {
            Destination::Alias(name) => self.resolve(name),
            Destination::Url(url) => Some(url.to_string()),
            Destination::Fragment(id) => Some(format!("#{id}")),
        }
    }
}
