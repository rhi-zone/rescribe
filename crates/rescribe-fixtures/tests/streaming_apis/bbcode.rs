//! Streaming-API cross-checks for bbcode-fmt.

use std::borrow::Cow;

use bbcode_fmt::{Block, Event, Inline, OwnedEvent, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

use crate::common::{find_input, fixtures_root};

/// Name and content of every bbcode fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("bbcode");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/bbcode dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read_to_string(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 10, "found only {} fixtures", inputs.len());
    inputs
}

fn owned_events(input: &str) -> Vec<OwnedEvent> {
    bbcode_fmt::events(input).map(Event::into_owned).collect()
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

fn block(block: &Block, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match block {
        Block::Paragraph {
            inlines: children, ..
        } => {
            out.push(Event::StartParagraph);
            inlines(children, out);
            return out.push(Event::EndParagraph);
        }
        Block::BlankLines { count, .. } => return out.push(Event::BlankLines { count: *count }),
        Block::CodeBlock { tag, content, .. } => {
            return out.push(Event::CodeBlock {
                tag: tag.clone(),
                content: owned(content),
            });
        }
        Block::Preformatted { tag, content, .. } => {
            return out.push(Event::Preformatted {
                tag: tag.clone(),
                content: owned(content),
            });
        }
        Block::HorizontalRule {
            tag, has_end_tag, ..
        } => {
            return out.push(Event::HorizontalRule {
                tag: tag.clone(),
                has_end_tag: *has_end_tag,
            });
        }
        Block::List { tag, items, .. } => {
            out.push(Event::StartList { tag: tag.clone() });
            for item in items {
                out.push(Event::StartListItem {
                    tag: item.tag.clone(),
                });
                blocks(&item.children, out);
                out.push(Event::EndListItem);
            }
            return out.push(Event::EndList);
        }
        Block::Table { tag, rows, .. } => {
            out.push(Event::StartTable { tag: tag.clone() });
            for row in rows {
                out.push(Event::StartTableRow {
                    tag: row.tag.clone(),
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell {
                        is_header: cell.is_header,
                        tag: cell.tag.clone(),
                    });
                    blocks(&cell.children, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            return out.push(Event::EndTable);
        }
        Block::Heading {
            level,
            tag,
            children,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                tag: tag.clone(),
            });
            inlines(children, out);
            return out.push(Event::EndHeading);
        }
        Block::Blockquote { tag, children, .. } => (
            Event::StartBlockquote { tag: tag.clone() },
            children,
            Event::EndBlockquote,
        ),
        Block::Alignment {
            kind,
            tag,
            children,
            ..
        } => (
            Event::StartAlignment {
                kind: *kind,
                tag: tag.clone(),
            },
            children,
            Event::EndAlignment,
        ),
        Block::Spoiler { tag, children, .. } => (
            Event::StartSpoiler { tag: tag.clone() },
            children,
            Event::EndSpoiler,
        ),
        Block::Indent { tag, children, .. } => (
            Event::StartIndent { tag: tag.clone() },
            children,
            Event::EndIndent,
        ),
    };
    out.push(start);
    blocks(children, out);
    out.push(end);
}

fn inline(inline: &Inline, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match inline {
        Inline::Text(s, _) => return out.push(Event::Text(owned(s))),
        Inline::LineBreak(_) => return out.push(Event::LineBreak),
        Inline::Code { tag, content, .. } => {
            return out.push(Event::InlineCode {
                tag: tag.clone(),
                content: owned(content),
            });
        }
        Inline::Noparse { tag, content, .. } => {
            return out.push(Event::Noparse {
                tag: tag.clone(),
                content: owned(content),
            });
        }
        Inline::BareLink { tag, url, .. } => {
            return out.push(Event::BareLink {
                tag: tag.clone(),
                url: owned(url),
            });
        }
        Inline::BareEmail { tag, addr, .. } => {
            return out.push(Event::BareEmail {
                tag: tag.clone(),
                addr: owned(addr),
            });
        }
        Inline::Image { tag, url, .. } => {
            return out.push(Event::InlineImage {
                tag: tag.clone(),
                url: url.as_deref().map(owned),
            });
        }
        Inline::Media {
            name, tag, content, ..
        } => {
            return out.push(Event::Media {
                name: name.clone(),
                tag: tag.clone(),
                content: owned(content),
            });
        }
        Inline::Bold { tag, children, .. } => (
            Event::StartBold { tag: tag.clone() },
            children,
            Event::EndBold,
        ),
        Inline::Italic { tag, children, .. } => (
            Event::StartItalic { tag: tag.clone() },
            children,
            Event::EndItalic,
        ),
        Inline::Underline { tag, children, .. } => (
            Event::StartUnderline { tag: tag.clone() },
            children,
            Event::EndUnderline,
        ),
        Inline::Strikethrough { tag, children, .. } => (
            Event::StartStrikethrough { tag: tag.clone() },
            children,
            Event::EndStrikethrough,
        ),
        Inline::Subscript { tag, children, .. } => (
            Event::StartSubscript { tag: tag.clone() },
            children,
            Event::EndSubscript,
        ),
        Inline::Superscript { tag, children, .. } => (
            Event::StartSuperscript { tag: tag.clone() },
            children,
            Event::EndSuperscript,
        ),
        Inline::Link { tag, children, .. } => (
            Event::StartLink { tag: tag.clone() },
            children,
            Event::EndLink,
        ),
        Inline::Email { tag, children, .. } => (
            Event::StartEmail { tag: tag.clone() },
            children,
            Event::EndEmail,
        ),
        Inline::Color { tag, children, .. } => (
            Event::StartColor { tag: tag.clone() },
            children,
            Event::EndColor,
        ),
        Inline::Size { tag, children, .. } => (
            Event::StartSize { tag: tag.clone() },
            children,
            Event::EndSize,
        ),
        Inline::Font { tag, children, .. } => (
            Event::StartFont { tag: tag.clone() },
            children,
            Event::EndFont,
        ),
        Inline::Span {
            name,
            tag,
            children,
            ..
        } => (
            Event::StartSpan {
                name: name.clone(),
                tag: tag.clone(),
            },
            children,
            Event::EndSpan,
        ),
    };
    out.push(start);
    inlines(children, out);
    out.push(end);
}

#[test]
fn bbcode_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let mut expected = Vec::new();
        blocks(&bbcode_fmt::parse(input).0.blocks, &mut expected);
        let actual = owned_events(input);
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() differs from the AST for fixture {name}:\n  AST:      {expected:?}\n  \
             events(): {actual:?}"
        ))
    });
    assert_or_known_failure("bbcode", "events", result);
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
    parser.feed(b"[b]Hello[/b]\n\nUnterminated tail");
    // Dropped without finish(): only what feed() delivered counts.
    drop(parser);
    if !delivered.contains(&Event::EndParagraph) {
        return Err(format!(
            "a finished paragraph wasn't delivered before finish(): {delivered:?}"
        ));
    }
    Ok(())
}

#[test]
fn bbcode_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("bbcode", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built = bbcode_fmt::emit(&bbcode_fmt::parse(&input).0);
        let mut writer = Writer::new(Vec::new());
        for event in bbcode_fmt::events(&input) {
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
    for event in [
        Event::StartParagraph,
        Event::Text("Hello".into()),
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
fn bbcode_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("bbcode", "streaming_writer", check_streaming_writer());
}
