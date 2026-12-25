//! A check that written Markdown says what it was meant to.

use std::fmt::Write as _;

use commonmark_fmt::{Block, CmDoc, Inline, TableRow};
use rescribe_format_api::Parse as _;

/// Whether `output`, written from `doc`, reads back as the same document.
/// Markers, and other choices between equivalent syntax, don't count.
pub fn is_same(doc: &CmDoc, output: &[u8]) -> bool {
    outline(doc) == outline(&CmDoc::parse(output).0)
}

/// The document as nested `(kind content)`, with parentheses and separators that
/// are control characters.
fn outline(doc: &CmDoc) -> String {
    let mut out = String::new();
    if let Some(front_matter) = &doc.frontmatter {
        node(&mut out, "front matter", |out| {
            let _ = write!(out, "{:?}", front_matter.kind);
            out.push_str(front_matter.content.trim_end());
        });
    }
    blocks(&doc.blocks, &mut out);
    for def in &doc.link_defs {
        node(&mut out, "definition", |out| {
            let title = def.title.as_deref().unwrap_or_default();
            let _ = write!(out, "{}\u{3}{}\u{3}{title}", def.label, def.url);
        });
    }
    out
}

fn node(out: &mut String, kind: &str, content: impl FnOnce(&mut String)) {
    out.push('\u{1}');
    out.push_str(kind);
    out.push('\u{3}');
    content(out);
    out.push('\u{2}');
}

fn blocks(list: &[Block], out: &mut String) {
    for block in list {
        match block {
            Block::Paragraph { inlines: c, .. } => node(out, "paragraph", |out| inlines(c, out)),
            Block::Heading {
                level, inlines: c, ..
            } => node(out, "heading", |out| {
                let _ = write!(out, "{level}\u{3}");
                inlines(c, out);
            }),
            Block::CodeBlock {
                language, content, ..
            } => node(out, "code block", |out| {
                let language = language.as_deref().unwrap_or_default();
                let _ = write!(out, "{language}\u{3}{content}");
            }),
            Block::HtmlBlock { content, .. } => {
                node(out, "html", |out| out.push_str(content.trim_end()));
            }
            Block::Blockquote { blocks: c, .. } => node(out, "quote", |out| blocks(c, out)),
            Block::List {
                kind, items, tight, ..
            } => node(out, "list", |out| {
                if let commonmark_fmt::ListKind::Ordered { start, .. } = kind {
                    let _ = write!(out, "{start}");
                }
                let _ = write!(out, "\u{3}{tight}");
                for item in items {
                    node(out, "item", |out| {
                        let _ = write!(out, "{:?}\u{3}", item.checked);
                        blocks(&item.blocks, out);
                    });
                }
            }),
            Block::ThematicBreak { .. } => node(out, "break", |_| {}),
            Block::Table {
                alignments,
                head,
                rows,
                ..
            } => node(out, "table", |out| {
                let _ = write!(out, "{alignments:?}");
                row(head, out);
                for r in rows {
                    row(r, out);
                }
            }),
            Block::FootnoteDefinition {
                label, blocks: c, ..
            } => node(out, "footnote", |out| {
                let _ = write!(out, "{label}\u{3}");
                blocks(c, out);
            }),
            Block::DefinitionList { items, .. } => node(out, "definitions", |out| {
                for item in items {
                    node(out, "term", |out| inlines(&item.term, out));
                    for definition in &item.definitions {
                        node(out, "definition", |out| blocks(definition, out));
                    }
                }
            }),
        }
    }
}

fn row(row: &TableRow, out: &mut String) {
    node(out, "row", |out| {
        for cell in &row.cells {
            node(out, "cell", |out| inlines(&cell.inlines, out));
        }
    });
}

fn inlines(list: &[Inline], out: &mut String) {
    for inline in list {
        match inline {
            Inline::Text { content, .. } => out.push_str(content),
            // An ATX heading has a space instead.
            Inline::SoftBreak { .. } => out.push(' '),
            Inline::HardBreak { .. } => node(out, "line break", |_| {}),
            Inline::Emphasis { inlines: c, .. } => node(out, "emphasis", |out| inlines(c, out)),
            Inline::Strong { inlines: c, .. } => node(out, "strong", |out| inlines(c, out)),
            Inline::Strikethrough { inlines: c, .. } => {
                node(out, "strikethrough", |out| inlines(c, out));
            }
            Inline::Code { content, .. } => node(out, "code", |out| out.push_str(content)),
            // `<b>a</b>` can be one node, but is read as three.
            Inline::HtmlInline { content, .. } => out.push_str(&content.replace('\n', " ")),
            Inline::Link {
                inlines: c,
                url,
                title,
                ..
            } => node(out, "link", |out| {
                let _ = write!(
                    out,
                    "{url}\u{3}{}\u{3}",
                    title.as_deref().unwrap_or_default()
                );
                inlines(c, out);
            }),
            Inline::Image {
                inlines: c,
                url,
                title,
                ..
            } => node(out, "image", |out| {
                let _ = write!(
                    out,
                    "{url}\u{3}{}\u{3}",
                    title.as_deref().unwrap_or_default()
                );
                inlines(c, out);
            }),
            Inline::FootnoteReference { label, .. } => {
                node(out, "reference", |out| out.push_str(label));
            }
            Inline::InlineMath { source, .. } => node(out, "math", |out| out.push_str(source)),
            Inline::DisplayMath { source, .. } => {
                node(out, "display math", |out| out.push_str(source));
            }
        }
    }
}
