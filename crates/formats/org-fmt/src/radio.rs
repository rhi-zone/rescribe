//! Radio links: text that repeats a `<<<radio target>>>`.
//!
//! A target counts for the whole document, including what comes before it, so
//! finding the links takes a complete tree. The event APIs cannot do it.

use std::collections::HashMap;

use crate::ast::{AffiliatedKeyword, Block, Inline, LinkForm, OrgDoc, Span, TableRow};

/// Longer targets are not matched, which bounds the work per character.
const MAX_TOKENS: usize = 256;

/// One unit of comparison. Case and the amount of whitespace do not matter.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Token {
    Space,
    Char(char),
    Open(u8),
    Close,
    /// An object no target can contain.
    Other,
}

/// A place between tokens: index into the inlines and byte offset into that
/// text. Offsets are 0 for other inlines.
type Cut = (usize, usize);

#[derive(Default)]
struct Tokens {
    tokens: Vec<Token>,
    /// Start and end of each token; `None` inside a nested object.
    cuts: Vec<Option<(Cut, Cut)>>,
}

impl Tokens {
    fn push(&mut self, token: Token, cut: Option<(Cut, Cut)>) {
        if token == Token::Space
            && self.tokens.last() == Some(&Token::Space)
            && let Some(last) = self.cuts.last_mut()
        {
            if let (Some(last), Some(cut)) = (last, cut) {
                last.1 = cut.1;
            }
            return;
        }
        self.tokens.push(token);
        self.cuts.push(cut);
    }

    fn chars(&mut self, text: &str, node: Option<usize>) {
        for (offset, c) in text.char_indices() {
            let token = if c.is_whitespace() {
                Token::Space
            } else {
                Token::Char(c.to_lowercase().next().unwrap_or(c))
            };
            let cut = node.map(|n| ((n, offset), (n, offset + c.len_utf8())));
            self.push(token, cut);
        }
    }

    fn add(&mut self, inlines: &[Inline], top: bool) {
        for (index, inline) in inlines.iter().enumerate() {
            let whole = top.then_some(((index, 0), (index + 1, 0)));
            let (kind, children, source): (u8, &[Inline], &str) = match inline {
                Inline::Text { text, .. } => {
                    self.chars(text, top.then_some(index));
                    continue;
                }
                Inline::SoftBreak { .. } => {
                    self.push(Token::Space, whole);
                    continue;
                }
                Inline::Bold(children, _) => (0, children, ""),
                Inline::Italic(children, _) => (1, children, ""),
                Inline::Underline(children, _) => (2, children, ""),
                Inline::Strikethrough(children, _) => (3, children, ""),
                Inline::Superscript { children, .. } => (4, children, ""),
                Inline::Subscript { children, .. } => (5, children, ""),
                Inline::Code { content, .. } => (6, &[], content),
                Inline::Entity { name, .. } => (7, &[], name),
                Inline::LatexMacro { source, .. } => (8, &[], source),
                _ => {
                    self.push(Token::Other, whole);
                    continue;
                }
            };
            self.push(Token::Open(kind), whole);
            self.chars(source, None);
            self.add(children, false);
            self.push(Token::Close, whole);
        }
    }

    fn new(inlines: &[Inline]) -> Self {
        let mut tokens = Tokens::default();
        tokens.add(inlines, true);
        tokens
    }
}

/// Targets as a trie over their tokens.
#[derive(Default)]
struct Targets {
    edges: HashMap<(usize, Token), usize>,
    /// Text of the target ending at a state. State 0 is the root.
    ends: HashMap<usize, String>,
}

impl Targets {
    fn add(&mut self, target: &[Inline]) {
        let tokens = Tokens::new(target).tokens;
        if tokens.is_empty() || tokens.len() > MAX_TOKENS {
            return;
        }
        let mut state = 0;
        for token in tokens {
            let next = self.edges.len() + 1;
            state = *self.edges.entry((state, token)).or_insert(next);
        }
        self.ends.entry(state).or_insert_with(|| plain_text(target));
    }

    /// The longest target at `start`: the index after its last token and its
    /// text.
    fn longest(&self, tokens: &[Token], start: usize) -> Option<(usize, &str)> {
        let mut state = 0;
        let mut best = None;
        for (index, token) in tokens.iter().enumerate().skip(start) {
            let Some(next) = self.edges.get(&(state, *token)) else {
                break;
            };
            state = *next;
            if let Some(text) = self.ends.get(&state)
                && !tokens.get(index + 1).copied().is_some_and(joins_words)
            {
                best = Some((index + 1, text.as_str()));
            }
        }
        best
    }
}

/// Whether a target cannot start or end next to this. Scripts written without
/// spaces between words are exempt.
fn joins_words(token: Token) -> bool {
    matches!(token, Token::Char(c) if c.is_alphanumeric() && c < '\u{2e80}')
}

/// The text of a target without its markup.
pub(crate) fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Code { content, .. } => out.push_str(content),
            Inline::LatexMacro { source, .. } => out.push_str(source),
            Inline::Entity { name, .. } => {
                out.push_str(crate::entity_text(name).unwrap_or(name));
            }
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript { children, .. }
            | Inline::Subscript { children, .. } => out.push_str(&plain_text(children)),
            _ => {}
        }
    }
    out
}

/// Copy the inlines between two cuts.
fn copy(inlines: &[Inline], from: Cut, to: Cut, out: &mut Vec<Inline>) {
    let last = to.0.min(inlines.len().saturating_sub(1));
    for (index, inline) in inlines.iter().enumerate().take(last + 1).skip(from.0) {
        let start = if index == from.0 { from.1 } else { 0 };
        let Inline::Text { text, span } = inline else {
            if index < to.0 {
                out.push(inline.clone());
            }
            continue;
        };
        let end = if index == to.0 { to.1 } else { text.len() };
        if start >= end {
            continue;
        }
        // Differs only for replaced invalid UTF-8.
        let is_verbatim = span.end - span.start == text.len();
        out.push(Inline::Text {
            text: text[start..end].to_string(),
            span: if is_verbatim {
                Span::new(span.start + start, span.start + end)
            } else {
                *span
            },
        });
    }
}

fn link(inlines: &mut Vec<Inline>, targets: &Targets) {
    let Tokens { tokens, cuts } = Tokens::new(inlines);
    let mut out = Vec::new();
    let mut done: Cut = (0, 0);
    let mut index = 0;
    while index < tokens.len() {
        let starts = matches!(tokens[index], Token::Char(_) | Token::Open(_))
            && (index == 0 || !joins_words(tokens[index - 1]));
        if starts
            && let Some((start, _)) = cuts[index]
            && let Some((next, text)) = targets.longest(&tokens, index)
            && let Some((_, end)) = cuts[next - 1]
        {
            copy(inlines, done, start, &mut out);
            let mut children = Vec::new();
            copy(inlines, start, end, &mut children);
            let span = match (children.first(), children.last()) {
                (Some(first), Some(last)) => Span::new(first.span().start, last.span().end),
                _ => Span::NONE,
            };
            out.push(Inline::Link {
                url: text.to_string(),
                form: LinkForm::Radio,
                children,
                span,
            });
            done = end;
            index = next;
        } else {
            index += 1;
        }
    }
    if done != (0, 0) {
        copy(inlines, done, (inlines.len(), 0), &mut out);
        *inlines = out;
    }
    for inline in inlines {
        match inline {
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript { children, .. }
            | Inline::Subscript { children, .. }
            | Inline::FootnoteDefinition { children, .. } => link(children, targets),
            _ => {}
        }
    }
}

fn collect(inlines: &mut Vec<Inline>, targets: &mut Targets) {
    for inline in inlines {
        match inline {
            Inline::RadioTarget { children, .. } => targets.add(children),
            Inline::Bold(children, _)
            | Inline::Italic(children, _)
            | Inline::Underline(children, _)
            | Inline::Strikethrough(children, _)
            | Inline::Superscript { children, .. }
            | Inline::Subscript { children, .. }
            | Inline::FootnoteDefinition { children, .. } => collect(children, targets),
            _ => {}
        }
    }
}

/// Call `f` on each run of inlines that a block holds directly.
fn each_run(blocks: &mut [Block], f: &mut dyn FnMut(&mut Vec<Inline>)) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. }
            | Block::Heading { inlines, .. }
            | Block::Verse { inlines, .. } => f(inlines),
            Block::Drawer { children, .. }
            | Block::GreaterBlock { children, .. }
            | Block::DynamicBlock { children, .. }
            | Block::FootnoteDef { children, .. } => each_run(children, f),
            Block::List { items, .. } => {
                for item in items {
                    if let Some(tag) = &mut item.tag {
                        f(tag);
                    }
                    each_run(&mut item.children, f);
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    if let TableRow::Cells { cells, .. } = row {
                        cells.iter_mut().for_each(|cell| f(&mut cell.inlines));
                    }
                }
            }
            Block::Affiliated {
                keywords, block, ..
            } => {
                for keyword in keywords {
                    if let AffiliatedKeyword::Caption { inlines, .. } = keyword {
                        f(inlines);
                    }
                }
                each_run(std::slice::from_mut(&mut **block), f);
            }
            _ => {}
        }
    }
}

impl OrgDoc {
    /// Turn text that repeats a radio target into [`LinkForm::Radio`] links.
    ///
    /// Parsing leaves this to the caller because it needs the whole document.
    /// The links are written back as the plain text they came from.
    pub fn resolve_radio_links(&mut self) {
        let mut targets = Targets::default();
        each_run(&mut self.blocks, &mut |run| collect(run, &mut targets));
        if !targets.ends.is_empty() {
            each_run(&mut self.blocks, &mut |run| link(run, &targets));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_format_api::Emit as _;

    fn links(input: &str) -> Vec<(String, String)> {
        let mut doc = crate::parse_str(input).0;
        doc.resolve_radio_links();
        assert_eq!(doc.emit(), crate::parse_str(input).0.emit());
        let mut links = Vec::new();
        each_run(&mut doc.blocks, &mut |run| {
            for inline in run.iter() {
                if let Inline::Link {
                    url,
                    form: LinkForm::Radio,
                    span,
                    ..
                } = inline
                {
                    links.push((url.clone(), input[span.start..span.end].to_string()));
                }
            }
        });
        links
    }

    #[test]
    fn matches_before_and_after_ignoring_case_and_line_breaks() {
        assert_eq!(
            links("A Big\n  word, bigwords.\n\nThe <<<big word>>> and big word.\n"),
            [
                ("big word".to_string(), "Big\n  word".to_string()),
                ("big word".to_string(), "big word".to_string()),
            ]
        );
    }

    #[test]
    fn matches_markup() {
        assert_eq!(
            links("<<<*important* information>>> x *important* information.\n"),
            [(
                "important information".to_string(),
                "*important* information".to_string()
            )]
        );
    }
}
