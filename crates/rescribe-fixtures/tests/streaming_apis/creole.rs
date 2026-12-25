//! Streaming-API cross-checks for creole.

use std::borrow::Cow;

use creole::{Block, Emit as _, Event, Inline, OwnedEvent, StreamingParser, Writer};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

use crate::common::{find_input, fixtures_root};

/// Name and content of every creole fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("creole");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/creole dir")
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
    creole::events(input).map(Event::into_owned).collect()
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
    match block {
        Block::Paragraph {
            inlines: children, ..
        } => {
            out.push(Event::StartParagraph);
            inlines(children, out);
            out.push(Event::EndParagraph);
        }
        Block::Heading {
            level,
            inlines: children,
            ..
        } => {
            out.push(Event::StartHeading { level: *level });
            inlines(children, out);
            out.push(Event::EndHeading);
        }
        Block::CodeBlock { content, .. } => {
            out.push(Event::StartCodeBlock);
            out.extend(
                content
                    .split_inclusive('\n')
                    .map(|line| Event::Text(owned(line))),
            );
            out.push(Event::EndCodeBlock);
        }
        Block::Blockquote {
            marker, children, ..
        } => {
            out.push(Event::StartBlockquote { marker: *marker });
            blocks(children, out);
            out.push(Event::EndBlockquote);
        }
        Block::List { ordered, items, .. } => {
            out.push(Event::StartList { ordered: *ordered });
            for item in items {
                out.push(Event::StartListItem);
                blocks(&item.blocks, out);
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::Table { rows, .. } => {
            out.push(Event::StartTable);
            for row in rows {
                out.push(Event::StartTableRow);
                for cell in &row.cells {
                    out.push(Event::StartTableCell {
                        is_header: cell.is_header,
                    });
                    inlines(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::DefinitionList { items, .. } => {
            out.push(Event::StartDefinitionList);
            for item in items {
                out.push(Event::StartDefinitionTerm);
                inlines(&item.term.inlines, out);
                out.push(Event::EndDefinitionTerm);
                for desc in &item.descs {
                    out.push(Event::StartDefinitionDesc {
                        same_line: desc.same_line,
                    });
                    inlines(&desc.inlines, out);
                    out.push(Event::EndDefinitionDesc);
                }
            }
            out.push(Event::EndDefinitionList);
        }
        Block::HorizontalRule(_) => out.push(Event::HorizontalRule),
    }
}

fn inline(inline: &Inline, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match inline {
        Inline::Text(s, _) => return out.push(Event::Text(owned(s))),
        Inline::Code(s, _) => return out.push(Event::InlineCode(owned(s))),
        Inline::Placeholder(s, _) => return out.push(Event::Placeholder(owned(s))),
        Inline::Plugin(s, _) => return out.push(Event::Plugin(owned(s))),
        Inline::LineBreak(_) => return out.push(Event::LineBreak),
        Inline::SoftBreak(_) => return out.push(Event::SoftBreak),
        Inline::Image { url, alt, .. } => {
            return out.push(Event::InlineImage {
                url: owned(url),
                alt: alt.as_deref().map(owned),
            });
        }
        Inline::Bold(ch, _) => (Event::StartBold, ch, Event::EndBold),
        Inline::Italic(ch, _) => (Event::StartItalic, ch, Event::EndItalic),
        Inline::Monospace(ch, _) => (Event::StartMonospace, ch, Event::EndMonospace),
        Inline::Superscript(ch, _) => (Event::StartSuperscript, ch, Event::EndSuperscript),
        Inline::Subscript(ch, _) => (Event::StartSubscript, ch, Event::EndSubscript),
        Inline::Underline(ch, _) => (Event::StartUnderline, ch, Event::EndUnderline),
        Inline::Link {
            url,
            children,
            syntax,
            ..
        } => (
            Event::StartLink {
                url: owned(url),
                syntax: *syntax,
            },
            children,
            Event::EndLink,
        ),
    };
    out.push(start);
    inlines(children, out);
    out.push(end);
}

#[test]
fn creole_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let mut expected = Vec::new();
        blocks(&creole::parse(input).0.blocks, &mut expected);
        let actual = owned_events(input);
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() differs from the AST for fixture {name}:\n  AST:      {expected:?}\n  \
             events(): {actual:?}"
        ))
    });
    assert_or_known_failure("creole", "events", result);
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
    parser.feed(b"= Hello\n\nUnterminated tail");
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
fn creole_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("creole", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built = String::from_utf8(creole::parse(&input).0.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in creole::events(&input) {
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
        Event::StartBold,
        Event::Text("Hello".into()),
        Event::EndBold,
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
fn creole_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("creole", "streaming_writer", check_streaming_writer());
}
