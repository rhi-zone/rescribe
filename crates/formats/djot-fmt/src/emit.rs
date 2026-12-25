//! AST to Djot text, by way of [`Writer`].
//!
//! With the whole tree at hand, fence lengths and delimiters that would be
//! misread are adjusted before they reach the writer.

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

pub(crate) fn emit(doc: &DjotDoc) -> Vec<u8> {
    let mut colons = Vec::new();
    div_lengths(&doc.blocks, false, &mut colons);
    let mut emitter = Emitter {
        writer: Writer::new(Vec::new()),
        colons: colons.into_iter(),
    };
    emitter.blocks(&doc.blocks);
    emitter.writer.finish()
}

/// Fence lengths for all divs, in document order.
///
/// Returns the longest fence among `blocks` that has to be shorter than those
/// of enclosing divs: one that needs a closing fence, because more follows in
/// the same container, or that has no class and so looks like a closing fence.
///
/// `after_marker`: the first block shares its line with the marker of the item
/// or footnote it is in, which keeps it from looking like a closing fence.
fn div_lengths(blocks: &[Block], after_marker: bool, out: &mut Vec<usize>) -> usize {
    let mut longest = 0;
    for (index, block) in blocks.iter().enumerate() {
        let inner = match block {
            Block::Div {
                class,
                colons,
                blocks: children,
                attr,
                ..
            } => {
                let slot = out.len();
                out.push(0);
                let inner = div_lengths(children, false, out);
                let own = (*colons).max(3).max(inner + 1);
                out[slot] = own;
                let looks_closing =
                    class.is_none() && !(after_marker && index == 0 && attr.is_empty());
                if looks_closing || index + 1 < blocks.len() {
                    own
                } else {
                    inner
                }
            }
            Block::Blockquote { blocks, .. } => {
                // Quote marks keep the fences inside from being seen.
                div_lengths(blocks, false, out);
                0
            }
            Block::FootnoteDef(def) => div_lengths(&def.blocks, true, out),
            Block::List { items, .. } => items
                .iter()
                .map(|item| div_lengths(&item.blocks, true, out))
                .max()
                .unwrap_or(0),
            Block::DefinitionList { items, .. } => items
                .iter()
                .map(|item| div_lengths(&item.definitions, item.term.is_empty(), out))
                .max()
                .unwrap_or(0),
            _ => 0,
        };
        longest = longest.max(inner);
    }
    longest
}

struct Emitter {
    writer: Writer<Vec<u8>>,
    colons: std::vec::IntoIter<usize>,
}

impl Emitter {
    fn event(&mut self, event: Event<'_>) {
        self.writer.write_event(event);
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Paragraph { inlines, attr, .. } => {
                self.event(Event::StartParagraph { attr: attr.clone() });
                self.inlines(inlines);
                self.event(Event::EndParagraph);
            }
            Block::Heading {
                level,
                inlines,
                attr,
                ..
            } => {
                self.event(Event::StartHeading {
                    level: *level,
                    attr: attr.clone(),
                });
                self.inlines(inlines);
                self.event(Event::EndHeading);
            }
            Block::Blockquote { blocks, attr, .. } => {
                self.event(Event::StartBlockquote { attr: attr.clone() });
                self.blocks(blocks);
                self.event(Event::EndBlockquote);
            }
            Block::List {
                kind,
                items,
                tight,
                attr,
                ..
            } => self.list(kind, items, *tight, attr),
            Block::CodeBlock {
                language,
                content,
                fence,
                attr,
                ..
            } => {
                self.event(Event::StartCodeBlock {
                    language: language.clone(),
                    fence: fence_for(*fence, content),
                    attr: attr.clone(),
                });
                self.event(Event::CodeBlockContent(content.as_str().into()));
                self.event(Event::EndCodeBlock);
            }
            Block::RawBlock {
                format,
                content,
                fence,
                attr,
                ..
            } => {
                self.event(Event::StartRawBlock {
                    format: format.clone(),
                    fence: fence_for(*fence, content),
                    attr: attr.clone(),
                });
                self.event(Event::RawBlockContent(content.as_str().into()));
                self.event(Event::EndRawBlock);
            }
            Block::Div {
                class,
                colons,
                blocks,
                attr,
                ..
            } => {
                let colons = self.colons.next().unwrap_or(*colons);
                self.event(Event::StartDiv {
                    class: class.clone(),
                    colons,
                    attr: attr.clone(),
                });
                self.blocks(blocks);
                self.event(Event::EndDiv);
            }
            Block::Table {
                caption,
                alignments,
                rows,
                attr,
                ..
            } => {
                self.event(Event::StartTable {
                    alignments: alignments.clone(),
                    attr: attr.clone(),
                });
                for row in rows {
                    self.event(Event::StartTableRow {
                        separator: row.separator.clone(),
                    });
                    for cell in &row.cells {
                        self.event(Event::StartTableCell {
                            alignment: cell.alignment,
                        });
                        self.inlines(&cell.inlines);
                        self.event(Event::EndTableCell);
                    }
                    self.event(Event::EndTableRow);
                }
                if let Some(caption) = caption {
                    self.event(Event::StartTableCaption);
                    self.inlines(caption);
                    self.event(Event::EndTableCaption);
                }
                self.event(Event::EndTable);
            }
            Block::ThematicBreak { marker, attr, .. } => self.event(Event::ThematicBreak {
                marker: *marker,
                attr: attr.clone(),
            }),
            Block::DefinitionList { items, attr, .. } => {
                self.event(Event::StartDefinitionList { attr: attr.clone() });
                for item in items {
                    self.event(Event::StartDefinitionTerm {
                        attr: item.term_attr.clone(),
                    });
                    self.inlines(&item.term);
                    self.event(Event::EndDefinitionTerm);
                    self.event(Event::StartDefinitionDesc);
                    self.blocks(&item.definitions);
                    self.event(Event::EndDefinitionDesc);
                }
                self.event(Event::EndDefinitionList);
            }
            Block::FootnoteDef(def) => {
                self.event(Event::StartFootnoteDef {
                    label: def.label.clone(),
                    attr: def.attr.clone(),
                });
                self.blocks(&def.blocks);
                self.event(Event::EndFootnoteDef);
            }
            Block::LinkDef(def) => self.event(Event::LinkDef {
                label: def.label.clone(),
                url: def.url.clone(),
                attr: def.attr.clone(),
            }),
            Block::Attributes { attr, .. } => {
                self.event(Event::BlockAttributes { attr: attr.clone() });
            }
        }
    }

    fn list(&mut self, kind: &ListKind, items: &[ListItem], tight: bool, attr: &Attr) {
        let recorded = items
            .iter()
            .any(|item| item.blank_before || !item.blank_lines.is_empty());
        self.event(Event::StartList {
            kind: kind.clone(),
            attr: attr.clone(),
        });
        let looks_roman = looks_roman(kind, items);
        for (index, item) in items.iter().enumerate() {
            if index > 0 && !tight && (item.blank_before || !recorded) {
                self.event(Event::BlankLine);
            }
            self.event(Event::StartListItem {
                checked: item.checked,
                // Any letter that is no numeral will do.
                number: if looks_roman && index == 1 {
                    Some(2)
                } else {
                    item.number
                },
            });
            let mut blanks = item.blank_lines.iter().peekable();
            for (index, block) in item.blocks.iter().enumerate() {
                let blank = if recorded {
                    blanks.next_if(|&&at| at == index).is_some()
                } else {
                    !matches!(block, Block::List { .. } | Block::DefinitionList { .. })
                };
                if index > 0 && !tight && blank {
                    self.event(Event::BlankLine);
                }
                self.block(block);
            }
            self.event(Event::EndListItem);
        }
        self.event(Event::EndList { tight });
    }

    fn inlines(&mut self, inlines: &[Inline]) {
        for (index, inline) in inlines.iter().enumerate() {
            self.inline(inline, index.checked_sub(1).map(|before| &inlines[before]));
        }
    }

    fn inline(&mut self, inline: &Inline, before: Option<&Inline>) {
        let (start, inlines, end) = match inline {
            Inline::Text { content, .. } => {
                return self.event(Event::Text(content.as_str().into()));
            }
            Inline::SoftBreak { .. } => return self.event(Event::SoftBreak),
            Inline::HardBreak { .. } => return self.event(Event::HardBreak),
            Inline::NonBreakingSpace { .. } => return self.event(Event::NonBreakingSpace),
            Inline::SmartPunct { kind, braced, .. } => {
                return self.event(Event::SmartPunct {
                    kind: *kind,
                    braced: *braced,
                });
            }
            Inline::Verbatim { content, attr, .. } => {
                return self.event(Event::Verbatim {
                    content: content.as_str().into(),
                    attr: attr.clone(),
                });
            }
            Inline::MathInline { content, attr, .. } => {
                return self.event(Event::MathInline {
                    content: content.as_str().into(),
                    attr: attr.clone(),
                });
            }
            Inline::MathDisplay { content, attr, .. } => {
                return self.event(Event::MathDisplay {
                    content: content.as_str().into(),
                    attr: attr.clone(),
                });
            }
            Inline::RawInline {
                format,
                content,
                attr,
                ..
            } => {
                return self.event(Event::RawInline {
                    format: format.clone(),
                    content: content.as_str().into(),
                    attr: attr.clone(),
                });
            }
            Inline::FootnoteRef { label, attr, .. } => {
                return self.event(Event::FootnoteRef {
                    label: label.clone(),
                    attr: attr.clone(),
                });
            }
            Inline::Symbol { name, attr, .. } => {
                return self.event(Event::Symbol {
                    name: name.clone(),
                    attr: attr.clone(),
                });
            }
            Inline::Autolink {
                url,
                is_email,
                attr,
                ..
            } => {
                return self.event(Event::Autolink {
                    url: url.clone(),
                    is_email: *is_email,
                    attr: attr.clone(),
                });
            }
            Inline::Attributes { attr, .. } => {
                return self.event(Event::InlineAttributes { attr: attr.clone() });
            }
            Inline::Emphasis {
                inlines,
                braced,
                attr,
                ..
            } => (
                Event::StartEmphasis {
                    braced: *braced || needs_braces(inlines),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndEmphasis,
            ),
            Inline::Strong {
                inlines,
                braced,
                attr,
                ..
            } => (
                Event::StartStrong {
                    braced: *braced || needs_braces(inlines),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndStrong,
            ),
            Inline::Subscript {
                inlines,
                braced,
                attr,
                ..
            } => (
                Event::StartSubscript {
                    braced: *braced || needs_braces(inlines),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndSubscript,
            ),
            Inline::Superscript {
                inlines,
                braced,
                attr,
                ..
            } => (
                Event::StartSuperscript {
                    braced: *braced || needs_braces(inlines),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndSuperscript,
            ),
            Inline::Quoted {
                kind,
                inlines,
                braced,
                attr,
                ..
            } => (
                Event::StartQuoted {
                    kind: *kind,
                    braced: *braced || needs_braces(inlines),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndQuoted,
            ),
            Inline::Delete { inlines, attr, .. } => (
                Event::StartDelete { attr: attr.clone() },
                inlines,
                Event::EndDelete,
            ),
            Inline::Insert { inlines, attr, .. } => (
                Event::StartInsert { attr: attr.clone() },
                inlines,
                Event::EndInsert,
            ),
            Inline::Highlight { inlines, attr, .. } => (
                Event::StartHighlight { attr: attr.clone() },
                inlines,
                Event::EndHighlight,
            ),
            Inline::Link {
                inlines,
                target,
                attr,
                ..
            } => (
                Event::StartLink {
                    target: target.clone(),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndLink,
            ),
            Inline::Image {
                inlines,
                target,
                attr,
                ..
            } => (
                Event::StartImage {
                    target: target.clone(),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndImage,
            ),
            Inline::Span {
                inlines,
                bare,
                attr,
                ..
            } => (
                Event::StartSpan {
                    bare: *bare && attr.has_attributes() && is_word(inlines, before),
                    attr: attr.clone(),
                },
                inlines,
                Event::EndSpan,
            ),
        };
        self.event(start);
        self.inlines(inlines);
        self.event(end);
    }
}

/// Whether all markers of an alphabetical list could be roman numerals, for
/// which the list would then be taken.
fn looks_roman(kind: &ListKind, items: &[ListItem]) -> bool {
    let ListKind::Ordered {
        style: OrderedStyle::LowerAlpha | OrderedStyle::UpperAlpha,
        start,
        ..
    } = kind
    else {
        return false;
    };
    (*start..=u32::MAX).zip(items).all(|(next, item)| {
        // i, v, x, l, c, d and m
        matches!(item.number.unwrap_or(next), 9 | 22 | 24 | 12 | 3 | 4 | 13)
    })
}

/// Whether content is out of reach of unbraced delimiters, which must touch it.
///
/// Only the end of the line and characters written as a space or tab count as
/// blank there. A hard break starts with a backslash.
fn needs_braces(inlines: &[Inline]) -> bool {
    const BLANK: [char; 4] = [' ', '\t', '\n', '\r'];
    let blank_start = match inlines.first() {
        Some(Inline::Text { content, .. }) => content.starts_with(BLANK),
        Some(Inline::SoftBreak { .. }) | None => true,
        _ => false,
    };
    let blank_end = match inlines.last() {
        Some(Inline::Text { content, .. }) => content.ends_with(BLANK),
        Some(
            Inline::SoftBreak { .. } | Inline::HardBreak { .. } | Inline::NonBreakingSpace { .. },
        ) => true,
        _ => false,
    };
    blank_start || blank_end
}

/// Whether attributes written directly after `inlines` attach to just that.
fn is_word(inlines: &[Inline], before: Option<&Inline>) -> bool {
    match inlines {
        [Inline::Text { content, .. }] => {
            !content.is_empty()
                && !content.contains(char::is_whitespace)
                && !matches!(before, Some(Inline::Text { content, .. })
                    if !content.ends_with(char::is_whitespace))
        }
        [Inline::SmartPunct { .. } | Inline::NonBreakingSpace { .. }] => true,
        _ => false,
    }
}

/// The fence, lengthened if a line of `content` would close it.
fn fence_for(fence: Fence, content: &str) -> Fence {
    let marker = match fence.marker {
        FenceMarker::Backtick => '`',
        FenceMarker::Tilde => '~',
    };
    let longest = content
        .lines()
        .map(|line| line.trim_matches([' ', '\t']))
        .filter(|line| line.chars().all(|c| c == marker))
        .map(str::len)
        .max()
        .unwrap_or(0);
    Fence {
        marker: fence.marker,
        len: fence.len.max(3).max(longest + 1),
    }
}

#[cfg(test)]
mod tests {
    use crate::*;

    #[track_caller]
    fn round_trip(input: &str) -> String {
        let (doc, _) = parse_str(input);
        let output = String::from_utf8(doc.emit()).unwrap();
        let (again, _) = parse_str(&output);
        assert_eq!(doc.strip_spans(), again.strip_spans(), "wrote {output:?}");
        let mut writer = Writer::new(Vec::new());
        for event in events_str(input) {
            writer.write_event(event);
        }
        assert_eq!(String::from_utf8(writer.finish()).unwrap(), output);
        output
    }

    #[test]
    fn round_trips() {
        for input in [
            "# a *b*\n# c\n\nd\\\ne",
            "- a\n\n  - b\n\n  c\n- d",
            "- [ ] a\n- [x] ```\n      b\n      ```",
            "> - a\n>\n>   ```\n>   b\n>\n>     c\n>   ```",
            "c) x\nd) y\ne) z",
            "5) x\n8) y\n\ni. x\niv. y",
            ": a\n: b\n\n  c",
            ": - a\n\n  c",
            ":::: x\n::: y\na\n:::\nb\n::::",
            "::: x\n:::: y\na\n:::",
            "::: x\n- :::: y\n  a\n\nb\n:::",
            "|:-|-:|\n| a \\| `|` |\n|--|:-:|\n| b\\  | c |\n\n^ cap\n  more",
            "{#i .c k=\"a \\\" b\" % note %}\npara{.x} \"q 'r' s\" it's --- `` ` ``",
            "{.a}\n\nb",
            "{% c %}\n\nb",
            "{.a\n}\nb",
            "[a *b*][r] ![i](u \"x\") <http://x> <a@b> :s: $`x` `y`{=z}{.k}",
            "[^1]\\: x\n\n[^1]: a\n\n  b\n\n[r]: http://x\n  /y",
            "- a\n{.x}\n- b",
            "* a\n\n***",
            "1\\. a\n\n\\- b\n\n\\:a: x...y\\...",
            "*\\-*",
            "-\n  --",
            "`a",
            "a\\ ",
            "{*a *}*{_ b_}*",
            "- - -a\n- - b\n",
            "```{r}\nx\n```\n\n~~~ js{1,2}\ny\n~~~",
            "$$`\nx\n`",
            "The `\n` char and *more*.",
            "# `\n# `",
            "a `",
            "`a`{}`",
            "::: x\na\n\n{.k}\n:::\nnext",
            "::: x\n\n{% c %}\n:::\nnext",
            "## A\n### B",
            "- # a\n  ## b",
            "_\u{a0}x\u{a0}_",
            "*\\\nx*",
            "::::\n    + - ::::",
            "- > a\n  ```\n  b\n  ```",
            "- > {.a}\n  | x |",
            "- > a\n  > > b\n  {.k}\n  > c",
            "- | a |\n  ^ b\n  c",
        ] {
            round_trip(input);
        }
    }

    fn text(content: &str) -> Inline {
        Inline::Text {
            content: content.into(),
            span: Span::NONE,
        }
    }

    fn verbatim(content: &str) -> Inline {
        Inline::Verbatim {
            content: content.into(),
            attr: Attr::default(),
            span: Span::NONE,
        }
    }

    fn strong(inlines: Vec<Inline>, class: Option<&str>) -> Inline {
        Inline::Strong {
            inlines,
            braced: false,
            attr: Attr {
                classes: class.into_iter().map(str::to_string).collect(),
                ..Attr::default()
            },
            span: Span::NONE,
        }
    }

    fn quoted(kind: QuoteKind) -> Inline {
        Inline::Quoted {
            kind,
            inlines: Vec::new(),
            braced: false,
            attr: Attr::default(),
            span: Span::NONE,
        }
    }

    fn emitted(block: Block) -> String {
        String::from_utf8(
            DjotDoc {
                blocks: vec![block],
            }
            .emit(),
        )
        .unwrap()
    }

    #[test]
    fn what_cannot_be_empty_does_not_swallow_text() {
        for (inlines, output) in [
            (vec![text("a"), verbatim(""), text("b")], "ab\n"),
            (vec![text("."), verbatim(""), text("..")], "\\.\\.\\.\n"),
            (vec![text("a"), strong(vec![], None), text("b")], "ab\n"),
            (
                vec![text("."), strong(vec![], None), text("..")],
                "\\.\\.\\.\n",
            ),
            (vec![strong(vec![verbatim("")], None), text("b")], "b\n"),
            (vec![strong(vec![], Some("k")), text("b")], "[]{.k}b\n"),
            (vec![text("a "), verbatim("")], "a `\n"),
            (vec![quoted(QuoteKind::Double), text("b")], "{\"\"}b\n"),
        ] {
            let paragraph = Block::Paragraph {
                inlines,
                attr: Attr::default(),
                span: Span::NONE,
            };
            assert_eq!(emitted(paragraph.clone()), output, "{paragraph:?}");
        }
    }

    #[test]
    fn verbatim_does_not_become_a_code_block() {
        let content = "a\n`` ` b";
        let output = emitted(Block::Paragraph {
            inlines: vec![verbatim(content)],
            attr: Attr::default(),
            span: Span::NONE,
        });
        let (doc, _) = parse_str(&output);
        assert!(
            matches!(&doc.blocks[..], [Block::Paragraph { inlines, .. }]
                if matches!(inlines.last(), Some(Inline::Verbatim { content: again, .. }) if again == content)),
            "{output:?}"
        );
    }

    #[test]
    fn class_that_does_not_fit_on_a_fence_is_an_attribute() {
        let output = emitted(Block::Div {
            class: Some("a:b".into()),
            colons: 3,
            blocks: Vec::new(),
            attr: Attr::default(),
            span: Span::NONE,
        });
        assert_eq!(output, "{.a:b}\n:::\n:::\n");
    }

    #[test]
    fn alphabetical_list_of_numerals_stays_alphabetical() {
        let (mut doc, _) = parse_str("a. x\nb. y");
        let [Block::List { kind, .. }] = &mut doc.blocks[..] else {
            panic!("{doc:?}");
        };
        let ListKind::Ordered { start, .. } = kind else {
            panic!("{kind:?}");
        };
        *start = 3;
        let kind = kind.clone();
        let output = String::from_utf8(doc.emit()).unwrap();
        assert!(matches!(
            &parse_str(&output).0.blocks[..],
            [Block::List { kind: again, .. }] if *again == kind
        ));
    }

    #[test]
    fn constructed_lists_stay_apart() {
        let (doc, _) = parse_str("- a");
        let twice = DjotDoc {
            blocks: [doc.blocks.clone(), doc.blocks].concat(),
        };
        let output = String::from_utf8(twice.emit()).unwrap();
        assert_eq!(
            parse_str(&output).0.strip_spans(),
            twice.strip_spans(),
            "{output}"
        );
    }
}
