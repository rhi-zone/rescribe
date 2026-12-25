#![no_main]

//! commonmark-fmt native AST roundtrip fuzz target.
//!
//! Constructs an arbitrary CmDoc from fuzz data, emits it to CommonMark text,
//! parses back, and asserts structural equality (after strip_spans).
//!
//! Direction: arbitrary_commonmark_ast → emit → parse → assert equality
//!
//! Starting from an AST also catches what the parser would lose.

use commonmark_fmt::ast::{
    Block, CmDoc, CodeBlockStyle, EmphasisMarker, HardBreakStyle, HeadingStyle, Inline, ItemNumber,
    LinkDef, LinkKind, ListItem, ListKind, OrderedMarker, Span, ThematicBreakMarker,
};
use libfuzzer_sys::fuzz_target;
use rescribe_format_api::{Emit as _, Parse as _};

// ── Helpers to build a well-formed CmDoc from raw bytes ───────────────────────

/// Lowercase letters, for places with syntax of their own.
fn safe_str(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(b % 26 + b'a')).collect()
}

/// Text with markup characters, whitespace, and characters outside ASCII, all of
/// which the writer has to escape where they would mean something.
fn any_text(bytes: &[u8]) -> String {
    const CHARS: &[char] = &[
        'a', 'b', 'x', '1', '9', ' ', '\t', '\n', '\u{a0}', '\u{e9}', '\u{20ac}', '\u{201c}', '*',
        '_', '~', '`', '[', ']', '(', ')', '<', '>', '&', ';', '#', '-', '+', '=', '.', ':', '|',
        '!', '\\', '"', '\'', '$', '/',
    ];
    if bytes.is_empty() {
        return "x".to_string();
    }
    let chars = bytes.iter().map(|&b| CHARS[usize::from(b) % CHARS.len()]);
    chars.collect()
}

fn safe_text(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "x".to_string()
    } else {
        safe_str(bytes)
    }
}

struct Gen<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Gen<'a> {
    fn new(data: &'a [u8]) -> Self {
        Gen { data, pos: 0 }
    }

    fn byte(&mut self) -> u8 {
        if self.pos < self.data.len() {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        } else {
            0
        }
    }

    fn bytes(&mut self, n: usize) -> &[u8] {
        let start = self.pos;
        let end = (self.pos + n).min(self.data.len());
        self.pos = end;
        &self.data[start..end]
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn inline(&mut self, depth: u8) -> Inline {
        // At depth > 0 (inside markup spans), no HardBreak and no Link.
        // A HardBreak inside Emphasis/Strong/Link would be stripped by
        // strip_hard_breaks() when the span appears in a heading, potentially
        // leaving two Code spans adjacent (the HardBreak was their only separator).
        // Spans nest two deep. Three with only punctuation between them can't
        // always be written.
        let kind = match depth {
            0 => self.byte() % 6,
            1 => [0, 1, 3, 4][usize::from(self.byte() % 4)],
            _ => self.byte() % 2,
        };
        match kind {
            0 => Inline::Text {
                content: any_text(self.bytes(3)),
                span: Span::NONE,
            },
            1 => Inline::Code {
                content: safe_text(self.bytes(3)),
                span: Span::NONE,
            },
            2 => Inline::HardBreak {
                style: if self.byte() % 2 == 0 {
                    HardBreakStyle::Spaces
                } else {
                    HardBreakStyle::Backslash
                },
                span: Span::NONE,
            },
            3 => Inline::Emphasis {
                marker: EmphasisMarker::Asterisk,
                inlines: self.inlines(depth + 1, 1),
                span: Span::NONE,
            },
            4 => Inline::Strong {
                marker: EmphasisMarker::Asterisk,
                inlines: self.inlines(depth + 1, 1),
                span: Span::NONE,
            },
            // Link: safe URL only, no title to avoid title-escaping edge cases
            _ => Inline::Link {
                inlines: self.inlines(depth + 1, 1),
                url: format!("https://example.com/{}", safe_text(self.bytes(2))),
                title: None,
                kind: LinkKind::Inline,
                span: Span::NONE,
            },
        }
    }

    fn inlines(&mut self, depth: u8, min: usize) -> Vec<Inline> {
        if depth > 2 {
            return vec![Inline::Text {
                content: any_text(self.bytes(2)),
                span: Span::NONE,
            }];
        }
        let count = (self.byte() as usize % 3) + min;
        let raw: Vec<Inline> = (0..count).map(|_| self.inline(depth)).collect();
        // Merge adjacent Text nodes — roundtrip collapses them:
        // [Text "a", Text "b"] → [Text "ab"]
        let merged = merge_text(raw);
        // Collapse consecutive HardBreaks — two adjacent HardBreaks emit as
        // "  \n  \n" where the second line is all-spaces = blank line in
        // CommonMark §2.1, which acts as a paragraph separator.
        let merged = {
            let mut deduped: Vec<Inline> = Vec::new();
            for inline in merged {
                if matches!(&inline, Inline::HardBreak { .. })
                    && matches!(deduped.last(), Some(Inline::HardBreak { .. }))
                {
                    continue;
                }
                deduped.push(inline);
            }
            deduped
        };
        // HardBreaks at the boundaries of inline content don't roundtrip:
        // - Leading HardBreak: emits "  \n" with nothing before it, which
        //   the parser treats as a blank line and drops.
        // - Trailing HardBreak: CommonMark §6.7 says a hard break at the end
        //   of a block is just ignored trailing whitespace; it gets dropped.
        // Fix by wrapping boundary HardBreaks with Text nodes.
        let needs_prefix = matches!(merged.first(), Some(Inline::HardBreak { .. }));
        let needs_suffix = matches!(merged.last(), Some(Inline::HardBreak { .. }));
        let merged = if needs_prefix || needs_suffix {
            let mut out = Vec::new();
            if needs_prefix {
                out.push(Inline::Text {
                    content: "x".to_string(),
                    span: Span::NONE,
                });
            }
            out.extend(merged);
            if needs_suffix {
                out.push(Inline::Text {
                    content: "x".to_string(),
                    span: Span::NONE,
                });
            }
            merge_text(out)
        } else {
            merged
        };
        separate_spans(merged, depth > 0)
    }

    fn block(&mut self, depth: u8) -> Block {
        // Depth guard — prevents u8 overflow from deeply nested structures and
        // guarantees list items / blockquotes don't recurse forever.
        if depth > 2 {
            return Block::Paragraph {
                inlines: vec![Inline::Text {
                    content: any_text(self.bytes(2)),
                    span: Span::NONE,
                }],
                span: Span::NONE,
            };
        }
        let kind = self.byte() % if depth > 0 { 5 } else { 7 };
        match kind {
            0 => Block::Paragraph {
                inlines: self.inlines(0, 1),
                span: Span::NONE,
            },
            1 => {
                // Heading: level must be 1..=6.
                // HardBreaks don't roundtrip in ATX headings — the heading is a
                // single-line construct.  A HardBreak *anywhere* in the inline
                // tree (including inside nested Emphasis/Strong/Link) emits
                // "  \n" which splits the heading across lines.  Recursively
                // strip all HardBreaks, then merge adjacent Text nodes.
                let level = (self.byte() % 6) + 1;
                let raw = self.inlines(0, 1);
                let stripped = strip_hard_breaks(raw);
                let inlines = if stripped.is_empty() {
                    vec![Inline::Text {
                        content: "x".to_string(),
                        span: Span::NONE,
                    }]
                } else {
                    stripped
                };
                Block::Heading {
                    level,
                    style: HeadingStyle::Atx,
                    inlines,
                    span: Span::NONE,
                }
            }
            2 => {
                // CodeBlock: safe language tag and content with trailing newline
                let lang_bytes = self.bytes(2);
                let language = if lang_bytes.is_empty() {
                    None
                } else {
                    Some(safe_text(lang_bytes))
                };
                let content = format!("{}\n", safe_text(self.bytes(4)));
                Block::CodeBlock {
                    language,
                    content,
                    style: CodeBlockStyle::Backticks,
                    span: Span::NONE,
                }
            }
            3 => Block::Blockquote {
                blocks: self.blocks(depth + 1, 1),
                span: Span::NONE,
            },
            4 => {
                // Tight unordered list. Each item has exactly one block; multiple blocks per tight
                // item would emit as continuation lines and reparse as one
                // paragraph with SoftBreaks.
                let marker = ['-', '+', '*'][self.byte() as usize % 3];
                let n = (self.byte() as usize % 3) + 1;
                let items = (0..n)
                    .map(|_| ListItem {
                        blocks: vec![self.block(depth + 1)],
                        span: Span::NONE,
                        number: None,
                        checked: None,
                    })
                    .collect();
                Block::List {
                    kind: ListKind::Unordered { marker },
                    items,
                    tight: true,
                    span: Span::NONE,
                }
            }
            5 => {
                // Tight ordered list (Period marker for simplicity)
                let n = (self.byte() as usize % 3) + 1;
                let start = (self.byte() as u64 % 9) + 1;
                let items = (0..n)
                    .map(|i| ListItem {
                        number: Some(ItemNumber {
                            value: if i == 0 {
                                start
                            } else {
                                (self.byte() % 10).into()
                            },
                            digits: self.byte() % 3 + 1,
                        }),
                        blocks: vec![self.block(depth + 1)],
                        span: Span::NONE,
                        checked: None,
                    })
                    .collect();
                Block::List {
                    kind: ListKind::Ordered {
                        start,
                        marker: OrderedMarker::Period,
                    },
                    items,
                    tight: true,
                    span: Span::NONE,
                }
            }
            // Underscores, as the others are changed next to a bullet like them.
            _ => Block::ThematicBreak {
                marker: ThematicBreakMarker::Underscore,
                span: Span::NONE,
            },
        }
    }

    fn blocks(&mut self, depth: u8, _min: usize) -> Vec<Block> {
        if depth > 2 {
            return vec![Block::Paragraph {
                inlines: vec![Inline::Text {
                    content: any_text(self.bytes(2)),
                    span: Span::NONE,
                }],
                span: Span::NONE,
            }];
        }
        // Produce at most 2 blocks. More blocks at the same depth can cause
        // consecutive same-kind lists to merge on roundtrip (CommonMark spec
        // §5.3: two bullet lists separated by a blank line → single loose list).
        let count = (self.byte() as usize % 2) + 1;
        let result: Vec<Block> = (0..count).map(|_| self.block(depth)).collect();
        // Drop the second block if it's a List and the first is also a List —
        // two consecutive lists (same or different markers) in the same parent
        // emit with a blank line separator, which the parser merges into a
        // single loose list, destroying the two-block structure.
        if result.len() == 2 {
            if matches!(
                (&result[0], &result[1]),
                (Block::List { .. }, Block::List { .. })
            ) {
                return result.into_iter().take(1).collect();
            }
        }
        result
    }
}

/// Remove HardBreak nodes from heading inline content and re-normalize.
///
/// ATX headings are single-line; any HardBreak emits "  \n" which splits the
/// heading.  Since depth > 0 inlines never contain HardBreaks (inline() uses
/// % 2 at depth > 0), stripping is only needed at the top (depth=0) level.
///
/// After stripping, two Code/Emphasis spans that were only separated by a
/// HardBreak may be adjacent.  Re-apply separate_spans.
fn strip_hard_breaks(inlines: Vec<Inline>) -> Vec<Inline> {
    let stripped: Vec<Inline> = inlines
        .into_iter()
        .filter(|i| !matches!(i, Inline::HardBreak { .. }))
        .collect();
    separate_spans(merge_text(stripped), false)
}

/// Insert Text("x") between code spans side by side, which can't be written:
/// their backticks would make one run. With `all`, do so between spans of any
/// kind, as inside another span not every combination can be written.
fn separate_spans(inlines: Vec<Inline>, all: bool) -> Vec<Inline> {
    let is_code = |i: &Inline| matches!(i, Inline::Code { .. });
    let is_span = |i: &Inline| {
        is_code(i) || all && !matches!(i, Inline::Text { .. } | Inline::HardBreak { .. })
    };
    let mut out: Vec<Inline> = Vec::new();
    for inline in inlines {
        if is_span(&inline) && out.last().map_or(false, is_span) {
            out.push(Inline::Text {
                content: "x".to_string(),
                span: Span::NONE,
            });
        }
        out.push(inline);
    }
    out
}

fn merge_text(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Text { content, .. } => {
                if let Some(Inline::Text { content: prev, .. }) = out.last_mut() {
                    prev.push_str(&content);
                } else {
                    out.push(Inline::Text {
                        content,
                        span: Span::NONE,
                    });
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The writer may have to use the other marker for emphasis.
fn same_markers(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                same_inline_markers(inlines);
            }
            Block::Blockquote { blocks, .. } => same_markers(blocks),
            Block::List { items, .. } => {
                for item in items {
                    same_markers(&mut item.blocks);
                }
            }
            _ => {}
        }
    }
}

fn same_inline_markers(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::Emphasis {
                marker, inlines, ..
            }
            | Inline::Strong {
                marker, inlines, ..
            } => {
                *marker = EmphasisMarker::Asterisk;
                same_inline_markers(inlines);
            }
            Inline::Link { inlines, .. } => same_inline_markers(inlines),
            _ => {}
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    let mut g = Gen::new(data);
    if g.remaining() < 2 {
        return;
    }

    // Use g.blocks() to get the same consecutive-list filter applied to
    // nested block sequences.
    let blocks = g.blocks(0, 1);
    // Two labels, so that some are repeated.
    let link_defs = (0..g.byte() % 4)
        .map(|_| LinkDef {
            label: ["r", "s"][usize::from(g.byte() % 2)].to_string(),
            url: format!("/{}", safe_text(g.bytes(2))),
            title: (g.byte() % 2 == 0).then(|| any_text(g.bytes(2)).replace('\n', " ")),
            span: Span::NONE,
        })
        .collect();
    let doc = CmDoc {
        blocks,
        link_defs,
        frontmatter: None,
    };

    // Emit — must not panic.
    let emitted = doc.emit();

    // Parse back — must not panic.
    let (mut reparsed, _diags) = CmDoc::parse(&emitted);
    same_markers(&mut reparsed.blocks);

    // Structural equality after strip_spans.
    // parse(emit(doc)).strip_spans() == doc.strip_spans()
    assert_eq!(
        doc.strip_spans(),
        reparsed.strip_spans(),
        "commonmark-fmt roundtrip mismatch\n  emitted: {}",
        String::from_utf8_lossy(&emitted),
    );
});
