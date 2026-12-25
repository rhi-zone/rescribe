//! AST to Textile, by way of the streaming [`Writer`].

use crate::ast::{Block, DefinitionStyle, Inline, RowGroup, TableRow, TextileDoc};
use crate::events::TextileEvent as E;
use crate::inline::{closes_before, opens_after};
use crate::writer::Writer;

/// Write the document as Textile.
///
/// For a document that came from the parser, parsing the result gives it back.
pub fn emit(doc: &TextileDoc) -> String {
    let mut w = Writer::new(Vec::new());
    for block in &doc.blocks {
        emit_block(block, &mut w);
    }
    String::from_utf8(w.finish()).unwrap_or_default()
}

fn emit_block(block: &Block, w: &mut Writer<Vec<u8>>) {
    let (start, inlines, end) = match block {
        Block::Paragraph {
            inlines,
            attrs,
            bare,
            ..
        } => (
            E::StartParagraph {
                attrs: attrs.clone(),
                bare: *bare,
            },
            inlines,
            E::EndParagraph,
        ),
        Block::Heading {
            level,
            inlines,
            attrs,
            ..
        } => (
            E::StartHeading {
                level: *level,
                attrs: attrs.clone(),
            },
            inlines,
            E::EndHeading,
        ),
        Block::FootnoteDef {
            label,
            attrs,
            inlines,
            ..
        } => (
            E::StartFootnoteDef {
                label: label.clone(),
                attrs: attrs.clone(),
            },
            inlines,
            E::EndFootnoteDef,
        ),
        Block::NoteDef {
            label,
            backlinks,
            attrs,
            inlines,
            ..
        } => (
            E::StartNoteDef {
                label: label.clone(),
                backlinks: *backlinks,
                attrs: attrs.clone(),
            },
            inlines,
            E::EndNoteDef,
        ),
        Block::Blockquote {
            blocks,
            attrs,
            cite,
            extended,
            ..
        } => {
            let start = E::StartBlockquote {
                attrs: attrs.clone(),
                cite: cite.clone(),
                extended: *extended || blocks.windows(2).any(|w| needs_blank_line(&w[0], &w[1])),
            };
            return emit_blocks(start, blocks, E::EndBlockquote, w);
        }
        Block::List { ordered, items, .. } => {
            w.write_event(E::StartList { ordered: *ordered });
            for item in items {
                let start = E::StartListItem {
                    attrs: item.attrs.clone(),
                    number: item.number.clone(),
                };
                emit_blocks(start, &item.blocks, E::EndListItem, w);
            }
            w.write_event(E::EndList);
            return;
        }
        Block::DefinitionList { style, items, .. } => {
            w.write_event(E::StartDefinitionList { style: *style });
            for item in items {
                let attrs = item.attrs.clone();
                let (start, end) = if item.is_term {
                    (E::StartDefinitionTerm { attrs }, E::EndDefinitionTerm)
                } else {
                    (E::StartDefinitionDesc { attrs }, E::EndDefinitionDesc)
                };
                emit_blocks(start, &item.blocks, end, w);
            }
            w.write_event(E::EndDefinitionList);
            return;
        }
        Block::Table {
            attrs,
            summary,
            caption,
            columns,
            rows,
            ..
        } => {
            w.write_event(E::StartTable {
                attrs: attrs.clone(),
                summary: summary.clone(),
            });
            if let Some(caption) = caption {
                let start = E::StartTableCaption {
                    attrs: caption.attrs.clone(),
                };
                emit_content(start, &caption.inlines, E::EndTableCaption, w);
            }
            if let Some(spec) = columns {
                w.write_event(E::TableColumns { spec: spec.clone() });
            }
            for row in rows {
                emit_row(row, &row.group, w);
            }
            w.write_event(E::EndTable);
            return;
        }
        Block::CodeBlock {
            content,
            preformatted,
            attrs,
            ..
        } => {
            return w.write_event(E::CodeBlock {
                content: content.into(),
                preformatted: *preformatted,
                attrs: attrs.clone(),
            });
        }
        Block::NoteList {
            attrs,
            start,
            backlinks,
            unreferenced,
            ..
        } => {
            return w.write_event(E::NoteList {
                attrs: attrs.clone(),
                start: *start,
                backlinks: *backlinks,
                unreferenced: *unreferenced,
            });
        }
        Block::LinkAlias { name, url, .. } => {
            return w.write_event(E::LinkAlias {
                name: name.clone(),
                url: url.clone(),
            });
        }
        Block::HorizontalRule { .. } => return w.write_event(E::HorizontalRule),
        Block::Comment { content, .. } => {
            return w.write_event(E::Comment {
                content: content.into(),
            });
        }
        Block::Raw { content, .. } => {
            return w.write_event(E::RawBlock {
                content: content.into(),
            });
        }
        Block::Html { content, .. } => {
            return w.write_event(E::HtmlBlock {
                content: content.into(),
            });
        }
    };
    emit_content(start, inlines, end, w);
}

/// Whether two blocks of a quotation, written on consecutive lines, would be
/// read as something else.
fn needs_blank_line(first: &Block, second: &Block) -> bool {
    let is_redcloth = |block: &Block| {
        matches!(
            block,
            Block::DefinitionList {
                style: DefinitionStyle::RedCloth,
                ..
            }
        )
    };
    match (first, second) {
        (Block::LinkAlias { .. }, Block::HorizontalRule { .. }) => true,
        (Block::LinkAlias { .. }, _) => false,
        (_, Block::Paragraph { .. } | Block::HorizontalRule { .. }) => true,
        (Block::HorizontalRule { .. } | Block::Table { .. }, _) => true,
        (
            Block::List { .. } | Block::DefinitionList { .. },
            Block::Table { .. } | Block::LinkAlias { .. },
        ) => true,
        (Block::List { ordered: a, .. }, Block::List { ordered: b, .. }) => a == b,
        (Block::DefinitionList { .. }, Block::DefinitionList { .. }) => true,
        (Block::List { .. }, second) => is_redcloth(second),
        (first, _) => is_redcloth(first),
    }
}

fn emit_blocks(start: E<'_>, blocks: &[Block], end: E<'_>, w: &mut Writer<Vec<u8>>) {
    w.write_event(start);
    for block in blocks {
        emit_block(block, w);
    }
    w.write_event(end);
}

fn emit_row(row: &TableRow, group: &Option<RowGroup>, w: &mut Writer<Vec<u8>>) {
    w.write_event(E::StartTableRow {
        attrs: row.attrs.clone(),
        group: group.clone(),
    });
    for cell in &row.cells {
        let start = E::StartTableCell {
            is_header: cell.is_header,
            attrs: cell.attrs.clone(),
            colspan: cell.colspan,
            rowspan: cell.rowspan,
        };
        emit_blocks(start, &cell.blocks, E::EndTableCell, w);
    }
    w.write_event(E::EndTableRow);
}

fn emit_content(start: E<'_>, inlines: &[Inline], end: E<'_>, w: &mut Writer<Vec<u8>>) {
    w.write_event(start);
    for inline in inlines {
        emit_inline(inline, w);
    }
    w.write_event(end);
}

fn emit_inline(inline: &Inline, w: &mut Writer<Vec<u8>>) {
    w.write_event(match inline {
        Inline::Phrase {
            kind,
            attrs,
            cite,
            bracketed,
            children,
            ..
        } => {
            let start = E::StartPhrase {
                kind: *kind,
                attrs: attrs.clone(),
                cite: cite.clone(),
                bracketed: *bracketed,
            };
            return emit_content(start, children, E::EndPhrase, w);
        }
        Inline::Link {
            url,
            title,
            attrs,
            bracketed,
            children,
            ..
        } => {
            let start = E::StartLink {
                url: url.clone(),
                title: title.clone(),
                attrs: attrs.clone(),
                bracketed: *bracketed,
            };
            return emit_content(start, children, E::EndLink, w);
        }
        Inline::Text(s, _) => E::Text(s.into()),
        Inline::Code(s, _) => E::InlineCode(s.into()),
        Inline::Raw(s, _) => E::RawInline { content: s.into() },
        Inline::Html(s, _) => E::HtmlInline { content: s.into() },
        Inline::Image {
            url,
            alt,
            attrs,
            href,
            bracketed,
            ..
        } => E::InlineImage {
            url: url.clone(),
            alt: alt.clone(),
            attrs: attrs.clone(),
            href: href.clone(),
            bracketed: *bracketed,
        },
        Inline::FootnoteRef { label, linked, .. } => E::FootnoteRef {
            label: label.clone(),
            linked: *linked,
        },
        Inline::NoteRef {
            label,
            attrs,
            linked,
            ..
        } => E::NoteRef {
            label: label.clone(),
            attrs: attrs.clone(),
            linked: *linked,
        },
        Inline::LineBreak(_) => E::LineBreak,
        Inline::SoftBreak(_) => E::SoftBreak,
        Inline::Acronym { text, title, .. } => E::Acronym {
            text: text.clone(),
            title: title.clone(),
        },
    });
}

/// Bracket the phrases, links and images that wouldn't be recognized next to
/// their siblings otherwise. For building inline content; the parser has set
/// `bracketed` already.
pub fn add_brackets(inlines: &mut [Inline]) {
    for i in 0..inlines.len() {
        let prev = i.checked_sub(1).map(|i| match &inlines[i] {
            Inline::Text(s, _) => s.chars().next_back().unwrap_or(' '),
            Inline::LineBreak(_) | Inline::SoftBreak(_) => ' ',
            Inline::Html(..) => '>',
            _ => '*',
        });
        let (current, rest) = inlines[i..].split_at_mut(1);
        let next = rest.first().map(|next| match next {
            Inline::Text(s, _) => s.as_str(),
            Inline::LineBreak(_) | Inline::SoftBreak(_) => " ",
            Inline::Html(..) => "<",
            _ => "*",
        });
        let next_char = next.and_then(|s| s.chars().next());
        let starts = prev.is_none_or(opens_after);
        let ends = next_char.is_none_or(closes_before);
        match &mut current[0] {
            Inline::Phrase { bracketed, .. } => *bracketed |= !starts || !ends,
            Inline::Link { url, bracketed, .. } => {
                let starts = prev.is_none_or(|c| c.is_ascii_whitespace() || "([{>".contains(c));
                *bracketed |= !starts || !ends_url(url, next);
            }
            Inline::Image {
                href, bracketed, ..
            } => {
                *bracketed |= !starts || !ends || href.as_ref().is_some_and(|h| !ends_url(h, next));
            }
            _ => {}
        }
    }
}

/// Whether `url` ends where it should when `next` follows it.
fn ends_url(url: &str, next: Option<&str>) -> bool {
    let trimmed = |c: char| "!?:.,;>-+_~%)".contains(c);
    let next = next.unwrap_or_default();
    let after = next.trim_start_matches(['.', ',', ';', ':', '!', '?']);
    !url.ends_with(trimmed)
        && !url.contains(['[', ']'])
        && (after.is_empty() || after.starts_with([' ', '\t', '\n', '"', '<']))
}

#[cfg(test)]
mod tests {
    use crate::ast::{BlockAttrs, PhraseKind, Span};
    use crate::parse::parse;

    use super::*;

    /// Parsing what was written gives the document back.
    #[test]
    fn round_trips() {
        for input in [
            "h1(c#i){color:red}[en]>. Title\nwith a break",
            "p. \n\np(x). \n\ntext",
            "bq.:http://x.org/ a\nb\n* c\n\nbq.. d\n\ne\n\n* f\n\np. g",
            "bc(rust).. a\n\n b\n\n\n  c\n\n###. d\n\npre. e\nf\n\nnotextile.. <a>\n\n<b>",
            "bc.. a\n\nb\n\np. c\n\n* d",
            "* a\n** b\n*** c\n*# d\n* e\n more\n\n#5 x\n# y\n\n#_ z",
            "; t\n: d\n\n- a := b\n- c := d\ne =:",
            "table(x). S\n|=. cap\n|:\\2. 10|\n|^.\n|_. a|\\2/3>. b|\n|-.\n(r). |c|@d|e@|\n||",
            "|=. centered|\nnext|",
            "a[1] b[2!] c[#n] d[(k)#m!]\n\nfn1^. x\n\nnote#n*. y\n\nnotelist:a^+.",
            "[al]http://x.org/\n\"a (t)\":al [\"b\":http://x.org/_]c",
            "*a* _b_ **c** __d__ -e- +f+ [^g^]h [~i~] ??j?? %{color:red}k%",
            "*_a_ @b@* [*x*]y ABC(d e) == raw == <br /> <!-- c --> &foo; &amp; &quot;",
            "!>(c)a.png(alt)!:http://x.org/ [!b.png!]c",
            "&#42;a* &#95;b_ &#34;c\":d &#33;e! &#64;f@ &#42; g\n\n&#42; h\n\nh&#49;. i\n\n&#45;--",
            "a * b - c 2*3 x_y \"q\" 'r' (s) 50% a@b.c wow! d: e; f=g <3 &c",
            "\"x \"*b*\" y\":u *a*\":z",
            "a\n | b\n&#124;c|",
            "|a\n|b\nc|* d\n* e|\n; f|<!-- | -->|\"g|h\":u|!i(|)!|",
            "|* a\n** b\n; c\n: d|\n|- e := f|&#42; g|\nh|i|\n|",
            "; a\n: b\n:: c\n;;(x) d\n* e\n*; f\n*: g",
            "- a\n- b := c\n- d\ne := f\ng",
            "* \"a\":b\n[b]http://x.org/\n* c",
            "bc[c++]. a\n\nbc[c#]. b\n\np(a, b#c d). e\n\n%{x: y}[e f]g%",
            "??(c):http://x.org/ d?? _&#58;e f_",
            " a\n* b\n\n<div>\n*c*\n</div>\n\np. d <div>\n\np. <div>",
            "<hr />\n\n<style>\na\n</style>\n\np. <hr />\n\np.. a\n\n<hr />\n\nbq.. b\n\nc\n\n<hr>",
            "\"$\":u \"&#36;\":u \"$(t)\":u \"\0\":a\0b",
            "|a|b|\n|c\n\n|a\n* b\n\n|a|\nb",
        ] {
            let doc = parse(input).0.strip_spans();
            let output = emit(&doc);
            let again = parse(&output).0.strip_spans();
            assert_eq!(doc, again, "\n{input}\n->\n{output}");
        }
    }

    #[test]
    fn plain_text_is_not_escaped() {
        for input in ["Hello, world!", "a - b * c", "x_y 50% \"q\" (s) a@b.c"] {
            assert_eq!(emit(&parse(input).0), format!("{input}\n\n"));
        }
    }

    #[test]
    fn brackets_are_added_within_words() {
        let text = |s: &str| Inline::Text(s.into(), Span::NONE);
        let mut inlines = vec![
            text("H"),
            Inline::Phrase {
                kind: PhraseKind::Subscript,
                attrs: BlockAttrs::default(),
                cite: None,
                bracketed: false,
                children: vec![text("2")],
                span: Span::NONE,
            },
            text("O"),
        ];
        add_brackets(&mut inlines);
        let doc = TextileDoc {
            blocks: vec![Block::Paragraph {
                inlines,
                attrs: BlockAttrs::default(),
                bare: false,
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        assert_eq!(emit(&doc), "H[~2~]O\n\n");
    }

    #[test]
    fn text_at_the_edge_of_a_phrase_does_not_join_its_delimiter() {
        for kind in [
            PhraseKind::Strong,
            PhraseKind::Bold,
            PhraseKind::Emphasis,
            PhraseKind::Citation,
            PhraseKind::Span,
        ] {
            let c = &kind.delimiter()[..1];
            for text in [
                c.repeat(3),
                format!("ab{}", c.repeat(2)),
                format!("ab{c}"),
                format!("{}ab", c.repeat(3)),
            ] {
                let doc = TextileDoc {
                    blocks: vec![Block::Paragraph {
                        inlines: vec![Inline::Phrase {
                            kind,
                            attrs: BlockAttrs::default(),
                            cite: None,
                            bracketed: false,
                            children: vec![Inline::Text(text, Span::NONE)],
                            span: Span::NONE,
                        }],
                        attrs: BlockAttrs::default(),
                        bare: false,
                        span: Span::NONE,
                    }],
                    span: Span::NONE,
                };
                let output = emit(&doc);
                assert_eq!(parse(&output).0.strip_spans(), doc, "{output}");
            }
        }
    }
}
