//! CommonMark emitter: walks a [`CmDoc`] and writes it with [`Writer`].

use std::iter::Peekable;
use std::slice::Iter;

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

/// Emit a document as CommonMark.
///
/// Parsing the result gives back `doc`, spans aside, unless it has something
/// that CommonMark can't express. The parser makes no such documents, as long as
/// spans still say where the link definitions go. In others, these change:
///
/// - Code spans side by side, strikethrough side by side, and spans with nothing
///   in them.
/// - Emphasis for which neither marker works, such as three spans of one kind
///   inside each other with only punctuation between their delimiters.
/// - A paragraph that starts with a comment or the tag of a block (`<div>x`),
///   which becomes an HTML block. So does one that starts with a line of only an
///   inline tag (`<b>`), unless a link definition is right before it.
/// - Line breaks in an ATX heading or table cell, which become spaces.
/// - A loose list of one item with one block, which becomes tight, unless a link
///   definition is in the item. A tight list becomes loose if only a blank line
///   keeps two of its blocks apart, such as two paragraphs.
/// - The marker of a list right after one of the same kind, and of emphasis next
///   to or directly inside emphasis of the same kind.
/// - An item's `number` of `None`, which becomes the number written.
pub(crate) fn emit(doc: &CmDoc) -> Vec<u8> {
    let mut walker = Walker {
        writer: Writer::new(Vec::new()),
        stack: vec![Pending::Blocks(doc.blocks.iter())],
        defs: doc.link_defs.iter().peekable(),
    };
    #[cfg(feature = "frontmatter")]
    if let Some(fm) = &doc.frontmatter {
        walker.writer.write_event(Event::FrontMatter {
            kind: fm.kind,
            content: fm.content.as_str().into(),
        });
    }
    walker.walk();
    walker.link_defs(None);
    // Writing to a Vec doesn't fail.
    walker.writer.finish().unwrap_or_default()
}

/// What is left to write: siblings, or the end of their parent. A stack of these
/// stands in for recursion, which deep nesting would overflow.
enum Pending<'a> {
    Blocks(Iter<'a, Block>),
    Inlines(Iter<'a, Inline>),
    Items(Iter<'a, ListItem>),
    #[cfg(feature = "tables")]
    Rows(Iter<'a, TableRow>),
    #[cfg(feature = "tables")]
    Cells(Iter<'a, TableCell>),
    #[cfg(feature = "definition-lists")]
    Groups(Iter<'a, DefinitionListItem>),
    #[cfg(feature = "definition-lists")]
    Definitions(Iter<'a, Vec<Block>>),
    /// The end of a leaf, span or list.
    End(Event<'a>),
    /// The end of a container, with that of its span.
    EndContainer(Event<'a>, usize),
}

struct Walker<'a> {
    writer: Writer<Vec<u8>>,
    stack: Vec<Pending<'a>>,
    defs: Peekable<Iter<'a, LinkDef>>,
}

impl<'a> Walker<'a> {
    /// Write the link definitions that come before an offset, or all.
    fn link_defs(&mut self, before: Option<usize>) {
        while let Some(def) = self.defs.next_if(|def| {
            before.is_none_or(|before| def.span != Span::NONE && def.span.start < before)
        }) {
            self.writer.write_event(Event::LinkDef {
                label: def.label.as_str().into(),
                url: def.url.as_str().into(),
                title: def.title.as_deref().map(Into::into),
            });
        }
    }

    fn walk(&mut self) {
        while let Some(mut top) = self.stack.pop() {
            // Each arm takes one sibling, if there is one left, and puts the rest
            // back beneath its children.
            macro_rules! next {
                ($iter:expr) => {
                    match $iter.next() {
                        Some(node) => {
                            self.stack.push(top);
                            node
                        }
                        None => continue,
                    }
                };
            }
            match &mut top {
                Pending::End(_) => {
                    if let Pending::End(event) = top {
                        self.writer.write_event(event);
                    }
                }
                Pending::EndContainer(_, end) => {
                    self.link_defs(Some(*end));
                    if let Pending::EndContainer(event, _) = top {
                        self.writer.write_event(event);
                    }
                }
                Pending::Blocks(iter) => {
                    let block = next!(iter);
                    self.link_defs(Some(block.span().start));
                    self.start_block(block);
                }
                Pending::Inlines(iter) => {
                    let inline = next!(iter);
                    self.start_inline(inline);
                }
                Pending::Items(iter) => {
                    let item = next!(iter);
                    self.writer.write_event(Event::StartItem {
                        number: item.number,
                        #[cfg(feature = "task-lists")]
                        checked: item.checked,
                    });
                    self.stack
                        .push(Pending::EndContainer(Event::EndItem, item.span.end));
                    self.stack.push(Pending::Blocks(item.blocks.iter()));
                }
                #[cfg(feature = "tables")]
                Pending::Rows(iter) => {
                    let row = next!(iter);
                    self.writer.write_event(Event::StartTableRow);
                    self.stack.push(Pending::End(Event::EndTableRow));
                    self.stack.push(Pending::Cells(row.cells.iter()));
                }
                #[cfg(feature = "tables")]
                Pending::Cells(iter) => {
                    let cell = next!(iter);
                    self.writer.write_event(Event::StartTableCell);
                    self.stack.push(Pending::End(Event::EndTableCell));
                    self.stack.push(Pending::Inlines(cell.inlines.iter()));
                }
                #[cfg(feature = "definition-lists")]
                Pending::Groups(iter) => {
                    let group = next!(iter);
                    self.writer.write_event(Event::StartDefinitionListTitle);
                    self.stack
                        .push(Pending::Definitions(group.definitions.iter()));
                    self.stack.push(Pending::End(Event::EndDefinitionListTitle));
                    self.stack.push(Pending::Inlines(group.term.iter()));
                }
                #[cfg(feature = "definition-lists")]
                Pending::Definitions(iter) => {
                    let blocks = next!(iter);
                    self.writer
                        .write_event(Event::StartDefinitionListDefinition);
                    self.stack
                        .push(Pending::End(Event::EndDefinitionListDefinition));
                    self.stack.push(Pending::Blocks(blocks.iter()));
                }
            }
        }
    }

    fn start_block(&mut self, block: &'a Block) {
        let (start, end, children) = match block {
            Block::Paragraph { inlines, .. } => (
                Event::StartParagraph,
                Event::EndParagraph,
                Pending::Inlines(inlines.iter()),
            ),
            Block::Heading {
                level,
                style,
                inlines,
                ..
            } => (
                Event::StartHeading {
                    level: *level,
                    style: *style,
                },
                Event::EndHeading { level: *level },
                Pending::Inlines(inlines.iter()),
            ),
            Block::Blockquote { blocks, span } => {
                self.writer.write_event(Event::StartBlockquote);
                let end = Pending::EndContainer(Event::EndBlockquote, span.end);
                self.stack.push(end);
                self.stack.push(Pending::Blocks(blocks.iter()));
                return;
            }
            Block::List {
                kind, items, tight, ..
            } => (
                Event::StartList {
                    kind: *kind,
                    tight: *tight,
                },
                Event::EndList,
                Pending::Items(items.iter()),
            ),
            Block::CodeBlock {
                language,
                content,
                style,
                ..
            } => {
                return self.writer.write_event(Event::CodeBlock {
                    language: language.as_deref().map(Into::into),
                    content: content.as_str().into(),
                    style: *style,
                });
            }
            Block::HtmlBlock { content, .. } => {
                return self
                    .writer
                    .write_event(Event::HtmlBlock(content.as_str().into()));
            }
            Block::ThematicBreak { marker, .. } => {
                return self
                    .writer
                    .write_event(Event::ThematicBreak { marker: *marker });
            }
            #[cfg(feature = "tables")]
            Block::Table {
                alignments,
                head,
                rows,
                ..
            } => {
                self.writer.write_event(Event::StartTable {
                    alignments: alignments.clone(),
                });
                self.writer.write_event(Event::StartTableHead);
                self.stack.push(Pending::End(Event::EndTable));
                self.stack.push(Pending::Rows(rows.iter()));
                self.stack.push(Pending::End(Event::EndTableHead));
                self.stack
                    .push(Pending::Rows(std::slice::from_ref(head).iter()));
                return;
            }
            #[cfg(feature = "footnotes")]
            Block::FootnoteDefinition {
                label,
                blocks,
                span,
            } => {
                self.writer.write_event(Event::StartFootnoteDefinition {
                    label: label.as_str().into(),
                });
                let end = Pending::EndContainer(Event::EndFootnoteDefinition, span.end);
                self.stack.push(end);
                self.stack.push(Pending::Blocks(blocks.iter()));
                return;
            }
            #[cfg(feature = "definition-lists")]
            Block::DefinitionList { items, tight, .. } => (
                Event::StartDefinitionList { tight: *tight },
                Event::EndDefinitionList,
                Pending::Groups(items.iter()),
            ),
        };
        self.writer.write_event(start);
        self.stack.push(Pending::End(end));
        self.stack.push(children);
    }

    fn start_inline(&mut self, inline: &'a Inline) {
        let (start, end, children) = match inline {
            Inline::Text { content, .. } => {
                return self
                    .writer
                    .write_event(Event::Text(content.as_str().into()));
            }
            Inline::SoftBreak { .. } => return self.writer.write_event(Event::SoftBreak),
            Inline::HardBreak { style, .. } => {
                return self.writer.write_event(Event::HardBreak { style: *style });
            }
            Inline::Code { content, .. } => {
                return self
                    .writer
                    .write_event(Event::Code(content.as_str().into()));
            }
            Inline::HtmlInline { content, .. } => {
                return self
                    .writer
                    .write_event(Event::HtmlInline(content.as_str().into()));
            }
            #[cfg(feature = "footnotes")]
            Inline::FootnoteReference { label, .. } => {
                return self.writer.write_event(Event::FootnoteReference {
                    label: label.as_str().into(),
                });
            }
            #[cfg(feature = "math")]
            Inline::InlineMath { source, .. } => {
                return self
                    .writer
                    .write_event(Event::InlineMath(source.as_str().into()));
            }
            #[cfg(feature = "math")]
            Inline::DisplayMath { source, .. } => {
                return self
                    .writer
                    .write_event(Event::DisplayMath(source.as_str().into()));
            }
            Inline::Emphasis {
                marker, inlines, ..
            } => (
                Event::StartEmphasis { marker: *marker },
                Event::EndEmphasis,
                inlines,
            ),
            Inline::Strong {
                marker, inlines, ..
            } => (
                Event::StartStrong { marker: *marker },
                Event::EndStrong,
                inlines,
            ),
            #[cfg(feature = "strikethrough")]
            Inline::Strikethrough {
                marker, inlines, ..
            } => (
                Event::StartStrikethrough { marker: *marker },
                Event::EndStrikethrough,
                inlines,
            ),
            Inline::Link {
                inlines,
                url,
                title,
                kind,
                ..
            } => (
                Event::StartLink {
                    url: url.as_str().into(),
                    title: title.as_deref().map(Into::into),
                    kind: kind.as_ref().map(|l| l.as_str().into()),
                },
                Event::EndLink,
                inlines,
            ),
            Inline::Image {
                inlines,
                url,
                title,
                kind,
                ..
            } => (
                Event::StartImage {
                    url: url.as_str().into(),
                    title: title.as_deref().map(Into::into),
                    kind: kind.as_ref().map(|l| l.as_str().into()),
                },
                Event::EndImage,
                inlines,
            ),
        };
        self.writer.write_event(start);
        self.stack.push(Pending::End(end));
        self.stack.push(Pending::Inlines(children.iter()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn roundtrip(input: &str) {
        let (ast, _) = parse(input.as_bytes());
        let out = emit(&ast);
        let (ast2, _) = parse(&out);
        assert_eq!(
            ast.strip_spans(),
            ast2.strip_spans(),
            "roundtrip failed for: {:?}\nemitted: {:?}",
            input,
            String::from_utf8_lossy(&out),
        );
    }

    #[test]
    fn test_roundtrip_paragraph() {
        roundtrip("Hello, world!\n");
    }

    #[test]
    fn test_roundtrip_heading() {
        roundtrip("# Heading 1\n\n## Heading 2\n");
    }

    #[test]
    fn test_roundtrip_emphasis() {
        roundtrip("This is *emphasized* and **strong** text.\n");
    }

    #[test]
    #[cfg(feature = "strikethrough")]
    fn test_roundtrip_strikethrough() {
        roundtrip("~~deleted text~~\n");
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn test_roundtrip_yaml_frontmatter() {
        roundtrip("---\ntitle: X\n---\n\nbody\n");
    }

    #[test]
    #[cfg(feature = "frontmatter")]
    fn test_roundtrip_toml_frontmatter() {
        roundtrip("+++\ntitle = \"X\"\n+++\n\nbody\n");
    }

    #[test]
    #[cfg(feature = "tables")]
    fn test_roundtrip_table() {
        roundtrip("| a | b |\n| --- | --- |\n| 1 | 2 |\n");
    }

    #[test]
    #[cfg(feature = "task-lists")]
    fn test_roundtrip_task_list() {
        roundtrip("- [ ] todo\n- [x] done\n");
    }

    #[test]
    #[cfg(feature = "footnotes")]
    fn test_roundtrip_footnote() {
        roundtrip("Text.[^1]\n\n[^1]: A note.\n");
    }

    #[test]
    #[cfg(feature = "footnotes")]
    fn test_roundtrip_footnote_multi_block() {
        roundtrip("Text.[^1]\n\n[^1]: First paragraph.\n\n    Second paragraph.\n");
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_roundtrip_definition_list_tight() {
        roundtrip("apple\n:   red fruit\n\norange\n:   orange fruit\n");
    }

    #[test]
    #[cfg(feature = "definition-lists")]
    fn test_roundtrip_definition_list_multi_def() {
        roundtrip("apple\n:   red fruit\n:   computer company\n");
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_roundtrip_inline_math() {
        roundtrip("Euler's identity: $e to the i pi plus 1 equals 0$\n");
    }

    #[test]
    #[cfg(feature = "math")]
    fn test_roundtrip_display_math() {
        roundtrip("$$a squared plus b squared equals c squared$$\n");
    }

    #[test]
    fn test_roundtrip_inline_code() {
        roundtrip("Use `code` here.\n");
    }

    #[test]
    fn test_roundtrip_code_block() {
        roundtrip("```rust\nfn main() {}\n```\n");
    }

    #[test]
    fn test_roundtrip_code_block_no_lang() {
        roundtrip("```\nsome code\n```\n");
    }

    #[test]
    fn test_roundtrip_blockquote() {
        roundtrip("> A quoted paragraph.\n");
    }

    #[test]
    fn test_roundtrip_blockquote_nested() {
        roundtrip("> > Nested quote.\n");
    }

    #[test]
    fn test_roundtrip_tight_list() {
        roundtrip("- one\n- two\n- three\n");
    }

    #[test]
    fn test_roundtrip_loose_list() {
        roundtrip("- one\n\n- two\n\n- three\n");
    }

    #[test]
    fn test_roundtrip_ordered_list() {
        roundtrip("1. first\n2. second\n3. third\n");
    }

    #[test]
    fn test_roundtrip_thematic_break() {
        roundtrip("---\n");
    }

    #[test]
    fn test_roundtrip_link() {
        roundtrip("[text](https://example.com)\n");
    }

    #[test]
    fn test_roundtrip_link_with_title() {
        roundtrip("[text](https://example.com \"My Title\")\n");
    }

    #[test]
    fn test_roundtrip_image() {
        roundtrip("![alt text](img.png)\n");
    }

    #[test]
    fn test_roundtrip_html_block() {
        roundtrip("<div>\ncontent\n</div>\n");
    }

    #[test]
    fn test_roundtrip_inline_html() {
        roundtrip("text <em>inline</em> html\n");
    }

    #[test]
    fn test_roundtrip_hard_break() {
        roundtrip("line one  \nline two\n");
    }

    #[test]
    fn test_roundtrip_nested_emphasis() {
        roundtrip("**bold and *nested* emphasis**\n");
    }

    #[test]
    fn test_roundtrip_multiple_blocks() {
        roundtrip("# Title\n\nA paragraph.\n\n- item one\n- item two\n");
    }

    #[test]
    fn test_roundtrip_nested_tight_list() {
        // Tight outer list whose first item contains a tight inner list.
        // Regression: emit() was adding a spurious blank line after the inner
        // list, causing the outer list to reparse as loose.
        roundtrip("- - x\n- x\n");
    }

    #[test]
    fn test_emit_produces_utf8() {
        let (ast, _) = parse(b"Hello");
        let out = emit(&ast);
        assert!(std::str::from_utf8(&out).is_ok());
    }
}
