//! Streaming-API cross-checks for djot-fmt.

use std::borrow::Cow;

use djot_fmt::{
    Attr, Block, Emit as _, Event, Inline, ListItem, OwnedEvent, StreamingParser, Writer,
};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

use crate::common::{find_input, fixtures_root};

/// Name and content of every djot fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("djot");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/djot dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read_to_string(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 50, "found only {} fixtures", inputs.len());
    inputs
}

fn owned_events(input: &str) -> Vec<OwnedEvent> {
    djot_fmt::events_str(input).map(Event::into_owned).collect()
}

/// Give each list the kind it ends up with. The AST has only that one, while
/// `events()` corrects its first reading with `Event::ListKind`.
fn settle_list_kinds(events: Vec<OwnedEvent>) -> Vec<OwnedEvent> {
    let mut out: Vec<OwnedEvent> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for event in events {
        match event {
            Event::ListKind(new) => {
                let &start = open.last().expect("ListKind outside a list");
                if let Event::StartList { kind, .. } = &mut out[start] {
                    *kind = new;
                }
                continue;
            }
            Event::StartList { .. } => open.push(out.len()),
            Event::EndList { .. } => {
                open.pop();
            }
            _ => {}
        }
        out.push(event);
    }
    out
}

fn owned(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_owned())
}

fn blocks(children: &[Block], out: &mut Vec<OwnedEvent>) {
    for child in children {
        block(child, out);
    }
}

fn inlines(children: &[Inline], out: &mut Vec<OwnedEvent>) {
    for child in children {
        inline(child, out);
    }
}

fn item(item: &ListItem, out: &mut Vec<OwnedEvent>) {
    if item.blank_before {
        out.push(Event::BlankLine);
    }
    out.push(Event::StartListItem {
        checked: item.checked,
        number: item.number,
    });
    for (index, child) in item.blocks.iter().enumerate() {
        if item.blank_lines.contains(&index) {
            out.push(Event::BlankLine);
        }
        block(child, out);
    }
    out.push(Event::EndListItem);
}

fn block(block: &Block, out: &mut Vec<OwnedEvent>) {
    match block {
        Block::Paragraph {
            inlines: children,
            attr,
            ..
        } => {
            out.push(Event::StartParagraph { attr: attr.clone() });
            inlines(children, out);
            out.push(Event::EndParagraph);
        }
        Block::Heading {
            level,
            inlines: children,
            attr,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                attr: attr.clone(),
            });
            inlines(children, out);
            out.push(Event::EndHeading);
        }
        Block::Blockquote {
            blocks: children,
            attr,
            ..
        } => {
            out.push(Event::StartBlockquote { attr: attr.clone() });
            blocks(children, out);
            out.push(Event::EndBlockquote);
        }
        Block::List {
            kind,
            items,
            tight,
            attr,
            ..
        } => {
            out.push(Event::StartList {
                kind: kind.clone(),
                attr: attr.clone(),
            });
            for child in items {
                item(child, out);
            }
            out.push(Event::EndList { tight: *tight });
        }
        Block::CodeBlock {
            language,
            content,
            fence,
            attr,
            ..
        } => {
            out.push(Event::StartCodeBlock {
                language: language.clone(),
                fence: *fence,
                attr: attr.clone(),
            });
            for line in content.split_inclusive('\n') {
                out.push(Event::CodeBlockContent(owned(line)));
            }
            out.push(Event::EndCodeBlock);
        }
        Block::RawBlock {
            format,
            content,
            fence,
            attr,
            ..
        } => {
            out.push(Event::StartRawBlock {
                format: format.clone(),
                fence: *fence,
                attr: attr.clone(),
            });
            for line in content.split_inclusive('\n') {
                out.push(Event::RawBlockContent(owned(line)));
            }
            out.push(Event::EndRawBlock);
        }
        Block::Div {
            class,
            colons,
            blocks: children,
            attr,
            ..
        } => {
            out.push(Event::StartDiv {
                class: class.clone(),
                colons: *colons,
                attr: attr.clone(),
            });
            blocks(children, out);
            out.push(Event::EndDiv);
        }
        Block::Table {
            caption,
            alignments,
            rows,
            attr,
            ..
        } => {
            out.push(Event::StartTable {
                alignments: alignments.clone(),
                attr: attr.clone(),
            });
            for row in rows {
                out.push(Event::StartTableRow {
                    separator: row.separator.clone(),
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell {
                        alignment: cell.alignment,
                    });
                    inlines(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            if let Some(caption) = caption {
                out.push(Event::StartTableCaption);
                inlines(caption, out);
                out.push(Event::EndTableCaption);
            }
            out.push(Event::EndTable);
        }
        Block::ThematicBreak { marker, attr, .. } => out.push(Event::ThematicBreak {
            marker: *marker,
            attr: attr.clone(),
        }),
        Block::DefinitionList { items, attr, .. } => {
            out.push(Event::StartDefinitionList { attr: attr.clone() });
            for item in items {
                out.push(Event::StartDefinitionTerm {
                    attr: item.term_attr.clone(),
                });
                inlines(&item.term, out);
                out.push(Event::EndDefinitionTerm);
                out.push(Event::StartDefinitionDesc);
                blocks(&item.definitions, out);
                out.push(Event::EndDefinitionDesc);
            }
            out.push(Event::EndDefinitionList);
        }
        Block::FootnoteDef(def) => {
            out.push(Event::StartFootnoteDef {
                label: def.label.clone(),
                attr: def.attr.clone(),
            });
            blocks(&def.blocks, out);
            out.push(Event::EndFootnoteDef);
        }
        Block::LinkDef(def) => out.push(Event::LinkDef {
            label: def.label.clone(),
            url: def.url.clone(),
            attr: def.attr.clone(),
        }),
        Block::Attributes { attr, .. } => {
            out.push(Event::BlockAttributes { attr: attr.clone() });
        }
    }
}

fn inline(inline: &Inline, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match inline {
        Inline::Text { content, .. } => return out.push(Event::Text(owned(content))),
        Inline::SoftBreak { .. } => return out.push(Event::SoftBreak),
        Inline::HardBreak { .. } => return out.push(Event::HardBreak),
        Inline::NonBreakingSpace { .. } => return out.push(Event::NonBreakingSpace),
        Inline::SmartPunct { kind, braced, .. } => {
            return out.push(Event::SmartPunct {
                kind: *kind,
                braced: *braced,
            });
        }
        Inline::Verbatim { content, attr, .. } => {
            return out.push(Event::Verbatim {
                content: owned(content),
                attr: attr.clone(),
            });
        }
        Inline::MathInline { content, attr, .. } => {
            return out.push(Event::MathInline {
                content: owned(content),
                attr: attr.clone(),
            });
        }
        Inline::MathDisplay { content, attr, .. } => {
            return out.push(Event::MathDisplay {
                content: owned(content),
                attr: attr.clone(),
            });
        }
        Inline::RawInline {
            format,
            content,
            attr,
            ..
        } => {
            return out.push(Event::RawInline {
                format: format.clone(),
                content: owned(content),
                attr: attr.clone(),
            });
        }
        Inline::FootnoteRef { label, attr, .. } => {
            return out.push(Event::FootnoteRef {
                label: label.clone(),
                attr: attr.clone(),
            });
        }
        Inline::Symbol { name, attr, .. } => {
            return out.push(Event::Symbol {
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
            return out.push(Event::Autolink {
                url: url.clone(),
                is_email: *is_email,
                attr: attr.clone(),
            });
        }
        Inline::Attributes { attr, .. } => {
            return out.push(Event::InlineAttributes { attr: attr.clone() });
        }
        Inline::Emphasis {
            inlines,
            braced,
            attr,
            ..
        } => (
            Event::StartEmphasis {
                braced: *braced,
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
                braced: *braced,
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
                braced: *braced,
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
                braced: *braced,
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
                braced: *braced,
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
                bare: *bare,
                attr: attr.clone(),
            },
            inlines,
            Event::EndSpan,
        ),
    };
    out.push(start);
    inlines(children, out);
    out.push(end);
}

#[test]
fn djot_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let mut expected = Vec::new();
        blocks(&djot_fmt::parse_str(input).0.blocks, &mut expected);
        let actual = settle_list_kinds(owned_events(input));
        if expected == actual {
            return Ok(());
        }
        let at = expected
            .iter()
            .zip(&actual)
            .take_while(|(a, b)| a == b)
            .count();
        Err(format!(
            "events() differs from the AST for fixture {name} at event {at}:\n  AST:      {:?}\n  \
             events(): {:?}",
            expected.get(at),
            actual.get(at)
        ))
    });
    assert_or_known_failure("djot", "events", result);
}

fn check_streaming_parser() -> Result<(), String> {
    for (name, input) in inputs() {
        let expected = owned_events(&input);
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if streamed != expected {
                return Err(format!(
                    "StreamingParser differs from events() for fixture {name}, chunking \
                     {chunking}:\n  events():        {expected:?}\n  StreamingParser: {streamed:?}"
                ));
            }
        }
    }

    let mut delivered = Vec::new();
    let mut parser = StreamingParser::new(|e: OwnedEvent| delivered.push(e));
    parser.feed(b"# Hello\n\nUnterminated tail");
    // Dropped without finish(): only what feed() delivered counts.
    drop(parser);
    if !delivered.contains(&Event::EndHeading) {
        return Err(format!(
            "a finished heading wasn't delivered before finish(): {delivered:?}"
        ));
    }
    Ok(())
}

#[test]
fn djot_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("djot", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built =
            String::from_utf8(djot_fmt::parse_str(&input).0.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in djot_fmt::events_str(&input) {
            writer.write_event(event);
        }
        let streamed = String::from_utf8(writer.finish()).expect("output is UTF-8");
        if streamed != built {
            return Err(format!(
                "Writer differs from emit() for fixture {name}:\n  emit(): {built:?}\n  \
                 Writer: {streamed:?}"
            ));
        }
    }

    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
    let mut writer = Writer::new(ObservableSink(observed.clone()));
    let attr = Attr::default;
    for event in [
        Event::StartHeading {
            level: 1,
            attr: attr(),
        },
        Event::Text("Hello".into()),
        Event::EndHeading,
        Event::StartParagraph { attr: attr() },
        Event::Text("World".into()),
        Event::EndParagraph,
    ] {
        writer.write_event(event);
    }
    if observed.borrow().is_empty() {
        return Err("Writer wrote nothing before finish()".to_owned());
    }
    Ok(())
}

#[test]
fn djot_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("djot", "streaming_writer", check_streaming_writer());
}
