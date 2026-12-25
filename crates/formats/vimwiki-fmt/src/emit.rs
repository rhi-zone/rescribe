//! Builder writer: walks an AST and prints it through [`Writer`].

use std::borrow::Cow;

use crate::ast::*;
use crate::events::Event;
use crate::writer::Writer;

/// VimWiki has no escape syntax: text that looks like markup is markup when parsed again. This
/// holds only for documents built by hand; what the parser produces is read back unchanged.
/// [`misread_blocks`] finds the difference.
pub(crate) fn build(doc: &VimwikiDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    blocks(&doc.blocks, &mut |event| writer.write_event(event));
    writer.finish()
}

/// VimWiki source of one block, without the final line break.
#[cfg(feature = "rescribe")]
pub(crate) fn source(b: &Block) -> String {
    let mut writer = Writer::new(Vec::new());
    block(b, &mut |event| writer.write_event(event));
    let mut source = String::from_utf8_lossy(&writer.finish()).into_owned();
    if source.ends_with('\n') {
        source.pop();
    }
    source
}

/// Indexes of the top-level blocks of `doc` that `source`, its emitted form, does not read back
/// as, because text looks like markup or a construct cannot be written where it stands. White space
/// and choices without meaning, such as the indentation of a list, are not compared. When a block
/// was split or joined, only the first affected one is reported.
#[cfg(feature = "reader-ast")]
pub fn misread_blocks(doc: &VimwikiDoc, source: &str) -> Vec<usize> {
    let (again, _) = crate::parse::parse(source);
    let aligned = again.blocks.len() == doc.blocks.len();
    let mut misread = Vec::new();
    for (i, written) in doc.blocks.iter().enumerate() {
        let same = again
            .blocks
            .get(i)
            .is_some_and(|read| fingerprint(read) == fingerprint(written));
        if !same {
            misread.push(i);
            if !aligned {
                return misread;
            }
        }
    }
    if !aligned && !doc.blocks.is_empty() {
        misread.push(doc.blocks.len() - 1);
    }
    misread
}

/// The events of a block without what [`misread_blocks`] ignores.
#[cfg(feature = "reader-ast")]
fn fingerprint(b: &Block) -> String {
    let mut out = String::new();
    block(b, &mut |event| {
        let event = match event {
            Event::Text(text) => {
                out.extend(text.chars().filter(|c| !c.is_whitespace()));
                return;
            }
            Event::SoftBreak => return,
            Event::StartList { ordered, .. } => Event::StartList { ordered, indent: 0 },
            Event::StartDefinitionDesc { .. } => Event::StartDefinitionDesc { on_term_line: true },
            Event::StartComment { .. } => Event::StartComment {
                style: CommentStyle::Inline,
            },
            Event::InlineCode { code, .. } => Event::InlineCode {
                code: Cow::Owned(code.replace('\n', " ")),
                delimiter: CodeDelimiter::Backtick,
            },
            other => other,
        };
        out.push('\0');
        out.push_str(&format!("{event:?}"));
        out.push('\0');
    });
    out
}

fn borrow(s: &str) -> Cow<'_, str> {
    Cow::Borrowed(s)
}

fn blocks<F: FnMut(Event<'_>)>(blocks: &[Block], w: &mut F) {
    for b in blocks {
        block(b, w);
    }
}

fn block<F: FnMut(Event<'_>)>(block: &Block, w: &mut F) {
    match block {
        Block::Paragraph { inlines: i, .. } => {
            w(Event::StartParagraph);
            inlines(i, w);
            w(Event::EndParagraph);
        }
        Block::Heading {
            level,
            centered,
            inlines: i,
            ..
        } => {
            w(Event::StartHeading {
                level: *level,
                centered: *centered,
            });
            inlines(i, w);
            w(Event::EndHeading);
        }
        Block::CodeBlock {
            attributes,
            content,
            ..
        } => {
            w(Event::StartCodeBlock {
                attributes: attributes.as_deref().map(Cow::Borrowed),
            });
            for line in content.split_terminator('\n') {
                w(Event::CodeLine(borrow(line)));
            }
            w(Event::EndCodeBlock);
        }
        Block::MathBlock {
            environment,
            content,
            ..
        } => {
            w(Event::StartMathBlock {
                environment: environment.as_deref().map(Cow::Borrowed),
            });
            for line in content.split_terminator('\n') {
                w(Event::MathLine(borrow(line)));
            }
            w(Event::EndMathBlock);
        }
        Block::Blockquote {
            style, blocks: b, ..
        } => {
            w(Event::StartBlockquote { style: *style });
            blocks(b, w);
            w(Event::EndBlockquote);
        }
        Block::List {
            ordered,
            indent,
            items,
            ..
        } => {
            w(Event::StartList {
                ordered: *ordered,
                indent: *indent,
            });
            for item in items {
                w(Event::StartListItem {
                    marker: borrow(&item.marker),
                    checkbox: item.checkbox,
                });
                blocks(&item.blocks, w);
                w(Event::EndListItem);
            }
            w(Event::EndList);
        }
        Block::Table { centered, rows, .. } => {
            w(Event::StartTable {
                centered: *centered,
            });
            for row in rows {
                table_row(row, w);
            }
            w(Event::EndTable);
        }
        Block::HorizontalRule { .. } => w(Event::HorizontalRule),
        Block::DefinitionList { items, .. } => {
            w(Event::StartDefinitionList);
            for item in items {
                if !item.term.is_empty() {
                    w(Event::StartDefinitionTerm);
                    inlines(&item.term, w);
                    w(Event::EndDefinitionTerm);
                }
                for definition in &item.definitions {
                    w(Event::StartDefinitionDesc {
                        on_term_line: definition.on_term_line,
                    });
                    inlines(&definition.inlines, w);
                    w(Event::EndDefinitionDesc);
                }
            }
            w(Event::EndDefinitionList);
        }
        Block::Placeholder { kind, value, .. } => placeholder(*kind, value.as_deref(), w),
        Block::PlainHtml { html, .. } => w(Event::PlainHtml(borrow(html))),
        Block::Comment { style, text, .. } => comment(*style, text, w),
    }
}

fn comment<F: FnMut(Event<'_>)>(style: CommentStyle, text: &str, w: &mut F) {
    w(Event::StartComment { style });
    for line in text.split('\n') {
        w(Event::CommentLine(borrow(line)));
    }
    w(Event::EndComment);
}

fn placeholder<F: FnMut(Event<'_>)>(kind: PlaceholderKind, value: Option<&str>, w: &mut F) {
    w(Event::Placeholder {
        kind,
        value: value.map(Cow::Borrowed),
    });
}

fn table_row<F: FnMut(Event<'_>)>(row: &TableRow, w: &mut F) {
    match row {
        TableRow::Cells { cells, .. } => {
            w(Event::StartTableRow);
            for cell in cells {
                w(Event::StartTableCell { kind: cell.kind });
                inlines(&cell.inlines, w);
                w(Event::EndTableCell);
            }
            w(Event::EndTableRow);
        }
        TableRow::Separator { columns, .. } => {
            w(Event::TableSeparator(columns.clone()));
        }
        TableRow::Comment { style, text, .. } => comment(*style, text, w),
        TableRow::Placeholder { kind, value, .. } => placeholder(*kind, value.as_deref(), w),
    }
}

fn span<F: FnMut(Event<'_>)>(start: Event<'_>, children: &[Inline], end: Event<'_>, w: &mut F) {
    w(start);
    inlines(children, w);
    w(end);
}

fn inlines<F: FnMut(Event<'_>)>(inlines: &[Inline], w: &mut F) {
    for i in inlines {
        inline(i, w);
    }
}

fn inline<F: FnMut(Event<'_>)>(inline: &Inline, w: &mut F) {
    match inline {
        Inline::Text(text, _) => w(Event::Text(borrow(text))),
        Inline::SoftBreak(_) => w(Event::SoftBreak),
        Inline::Bold(c, _) => span(Event::StartBold, c, Event::EndBold, w),
        Inline::Italic(c, _) => span(Event::StartItalic, c, Event::EndItalic, w),
        Inline::Strikethrough(c, _) => {
            span(Event::StartStrikethrough, c, Event::EndStrikethrough, w);
        }
        Inline::Superscript(c, _) => span(Event::StartSuperscript, c, Event::EndSuperscript, w),
        Inline::Subscript(c, _) => span(Event::StartSubscript, c, Event::EndSubscript, w),
        Inline::Code(code, delimiter, _) => w(Event::InlineCode {
            code: borrow(code),
            delimiter: *delimiter,
        }),
        Inline::Math(math, _) => w(Event::InlineMath(borrow(math))),
        Inline::Link {
            url, description, ..
        } => span(
            Event::StartLink {
                url: borrow(url),
                described: description.is_some(),
            },
            description.as_deref().unwrap_or_default(),
            Event::EndLink,
            w,
        ),
        Inline::Image {
            url, alt, style, ..
        } => w(Event::InlineImage {
            url: borrow(url),
            alt: alt.as_deref().map(Cow::Borrowed),
            style: style.as_deref().map(Cow::Borrowed),
        }),
        Inline::Url(url, _) => w(Event::Url(borrow(url))),
        Inline::Tags(tags, _) => w(Event::Tags(Cow::Owned(tags.join(":")))),
        Inline::Comment { style, text, .. } => comment(*style, text, w),
        Inline::Placeholder { kind, value, .. } => placeholder(*kind, value.as_deref(), w),
        Inline::Html(tag, _) => w(Event::InlineHtml(borrow(tag))),
        Inline::Keyword(word, _) => w(Event::Keyword(borrow(word))),
    }
}

/// First or last character of what an inline prints, as far as it can be part of a word or
/// blank; `None` stands for any other.
fn edge(inline: &Inline, last: bool) -> Option<char> {
    let (Inline::Text(s, _) | Inline::Url(s, _) | Inline::Keyword(s, _)) = inline else {
        return None;
    };
    if last {
        s.chars().next_back()
    } else {
        s.chars().next()
    }
}

/// Whether `delimiter` could close early on text within `inlines`.
fn holds(inlines: &[Inline], delimiter: &str) -> bool {
    let first = &delimiter[..1];
    inlines.iter().any(|inline| match inline {
        Inline::Text(s, _) => s.contains(delimiter) || s.starts_with(first) || s.ends_with(first),
        Inline::Bold(c, _) => delimiter == "*" || holds(c, delimiter),
        Inline::Italic(c, _) => delimiter == "_" || holds(c, delimiter),
        Inline::Strikethrough(c, _) => delimiter == "~~" || holds(c, delimiter),
        Inline::Superscript(c, _) => delimiter == "^" || holds(c, delimiter),
        Inline::Subscript(c, _) => delimiter == ",," || holds(c, delimiter),
        Inline::Link { description, .. } => {
            description.as_deref().is_some_and(|c| holds(c, delimiter))
        }
        _ => false,
    })
}

/// Prepare the inlines of one block or style for emitting. Style delimiters that would not be read
/// as such, for example inside a word, become HTML tags; comments get the style that fits where they
/// stand.
pub fn settle_delimiters(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    let mut rest = inlines.into_iter().peekable();
    while let Some(inline) = rest.next() {
        let (delimiter, open, close) = match &inline {
            Inline::Bold(..) => ("*", "<b>", "</b>"),
            Inline::Italic(..) => ("_", "<i>", "</i>"),
            Inline::Strikethrough(..) => ("~~", "<s>", "</s>"),
            Inline::Superscript(..) => ("^", "<sup>", "</sup>"),
            Inline::Subscript(..) => (",,", "<sub>", "</sub>"),
            Inline::Comment {
                style: CommentStyle::Block,
                text,
                ..
            } => {
                let own_line = matches!(out.last(), Some(Inline::SoftBreak(_)))
                    && matches!(rest.peek(), None | Some(Inline::SoftBreak(_)));
                out.push(if own_line {
                    inline
                } else {
                    Inline::Comment {
                        style: CommentStyle::Inline,
                        text: text.clone(),
                        span: Span::NONE,
                    }
                });
                continue;
            }
            _ => {
                out.push(inline);
                continue;
            }
        };
        let (Inline::Bold(children, _)
        | Inline::Italic(children, _)
        | Inline::Strikethrough(children, _)
        | Inline::Superscript(children, _)
        | Inline::Subscript(children, _)) = &inline
        else {
            continue;
        };
        let in_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let blank = |c: Option<char>| c.is_some_and(char::is_whitespace);
        let flanked = !matches!(delimiter, "*" | "_")
            || !(in_word(out.last().and_then(|i| edge(i, true)))
                || in_word(rest.peek().and_then(|i| edge(i, false)))
                || blank(children.first().and_then(|i| edge(i, false)))
                || blank(children.last().and_then(|i| edge(i, true))));
        if flanked && !children.is_empty() && !holds(children, delimiter) {
            out.push(inline);
            continue;
        }
        out.push(Inline::Html(open.to_string(), Span::NONE));
        if let Inline::Bold(children, _)
        | Inline::Italic(children, _)
        | Inline::Strikethrough(children, _)
        | Inline::Superscript(children, _)
        | Inline::Subscript(children, _) = inline
        {
            out.extend(children);
        }
        out.push(Inline::Html(close.to_string(), Span::NONE));
    }
    out
}
