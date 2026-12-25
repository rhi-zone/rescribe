//! Streaming-API cross-checks for tikiwiki.

use std::borrow::Cow;

use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use tikiwiki::{Block, Emit as _, Event, Inline, OwnedEvent, StreamingParser, Writer};

use crate::common::{find_input, fixtures_root};

/// Name and content of every tikiwiki fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("tikiwiki");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/tikiwiki dir")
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
    tikiwiki::tikiwiki_events(input)
        .map(Event::into_owned)
        .collect()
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
            fold,
            numbering,
            inlines: children,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                fold: *fold,
                numbering: *numbering,
            });
            inlines(children, out);
            out.push(Event::EndHeading);
        }
        Block::TitleBar {
            inlines: children, ..
        } => {
            out.push(Event::StartTitleBar);
            inlines(children, out);
            out.push(Event::EndTitleBar);
        }
        Block::CodeBlock {
            params, content, ..
        } => out.push(Event::CodeBlock {
            params: params.clone(),
            content: owned(content),
        }),
        Block::Preformatted { wiki, content, .. } => out.push(Event::Preformatted {
            wiki: *wiki,
            content: owned(content),
        }),
        Block::Blockquote {
            params,
            blocks: children,
            ..
        } => {
            out.push(Event::StartBlockquote {
                params: params.clone(),
            });
            blocks(children, out);
            out.push(Event::EndBlockquote);
        }
        Block::Container {
            kind,
            params,
            blocks: children,
            ..
        } => {
            out.push(Event::StartContainer {
                kind: *kind,
                params: params.clone(),
            });
            blocks(children, out);
            out.push(Event::EndContainer);
        }
        Block::List { ordered, items, .. } => {
            out.push(Event::StartList { ordered: *ordered });
            for item in items {
                out.push(Event::StartListItem {
                    implicit: item.implicit,
                    fold: item.fold,
                });
                inlines(&item.inlines, out);
                blocks(&item.children, out);
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::DefinitionList { items, .. } => {
            out.push(Event::StartDefinitionList);
            for item in items {
                out.push(Event::StartDefinitionItem);
                out.push(Event::StartDefinitionTerm);
                inlines(&item.term, out);
                out.push(Event::EndDefinitionTerm);
                out.push(Event::StartDefinitionDesc);
                inlines(&item.desc, out);
                out.push(Event::EndDefinitionDesc);
                out.push(Event::EndDefinitionItem);
            }
            out.push(Event::EndDefinitionList);
        }
        Block::Table { rows, .. } => {
            out.push(Event::StartTable);
            for row in rows {
                out.push(Event::StartTableRow {
                    delimiter: row.delimiter,
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell);
                    inlines(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::HorizontalRule { width, .. } => out.push(Event::HorizontalRule { width: *width }),
        Block::PageBreak { .. } => out.push(Event::PageBreak),
    }
}

fn inline(inline: &Inline, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match inline {
        Inline::Text(s, _) => return out.push(Event::Text(owned(s))),
        Inline::SoftBreak { .. } => return out.push(Event::SoftBreak),
        Inline::LineBreak { .. } => return out.push(Event::LineBreak),
        Inline::Code(s, _) => return out.push(Event::InlineCode(owned(s))),
        Inline::Nowiki(s, _) => return out.push(Event::Nowiki(owned(s))),
        Inline::Image {
            url, alt, params, ..
        } => {
            return out.push(Event::InlineImage {
                url: url.clone(),
                alt: alt.clone(),
                params: params.clone(),
            });
        }
        Inline::Preformatted { wiki, content, .. } => {
            return out.push(Event::InlinePreformatted {
                wiki: *wiki,
                content: owned(content),
            });
        }
        Inline::Comment { html, content, .. } => {
            return out.push(Event::Comment {
                html: *html,
                content: owned(content),
            });
        }
        Inline::CharRef { source, ch, .. } => {
            return out.push(Event::CharRef {
                source: owned(source),
                ch: *ch,
            });
        }
        Inline::Plugin {
            name, args, body, ..
        } => {
            return out.push(Event::Plugin {
                name: owned(name),
                args: owned(args),
                body: body.as_deref().map(owned),
            });
        }
        Inline::Bold(ch, _) => (Event::StartBold, ch, Event::EndBold),
        Inline::Italic(ch, _) => (Event::StartItalic, ch, Event::EndItalic),
        Inline::Underline(ch, _) => (Event::StartUnderline, ch, Event::EndUnderline),
        Inline::Strikethrough(ch, _) => (Event::StartStrikethrough, ch, Event::EndStrikethrough),
        Inline::Superscript(ch, _) => (Event::StartSuperscript, ch, Event::EndSuperscript),
        Inline::Subscript(ch, _) => (Event::StartSubscript, ch, Event::EndSubscript),
        Inline::Box(ch, _) => (Event::StartBox, ch, Event::EndBox),
        Inline::Center(ch, _) => (Event::StartCenter, ch, Event::EndCenter),
        Inline::Color {
            foreground,
            background,
            children,
            ..
        } => (
            Event::StartColor {
                foreground: owned(foreground),
                background: background.as_deref().map(owned),
            },
            children,
            Event::EndColor,
        ),
        Inline::Link {
            url,
            children,
            relation,
            ..
        } => (
            Event::StartLink {
                url: owned(url),
                relation: relation.as_deref().map(owned),
            },
            children,
            Event::EndLink,
        ),
        Inline::WikiLink {
            page,
            anchor,
            relation,
            children,
            ..
        } => (
            Event::StartWikiLink {
                page: owned(page),
                anchor: anchor.as_deref().map(owned),
                relation: relation.as_deref().map(owned),
            },
            children,
            Event::EndWikiLink,
        ),
    };
    out.push(start);
    inlines(children, out);
    out.push(end);
}

#[test]
fn tikiwiki_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let mut expected = Vec::new();
        blocks(&tikiwiki::parse(input).0.blocks, &mut expected);
        let actual = owned_events(input);
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() differs from the AST for fixture {name}:\n  AST:      {expected:?}\n  \
             events(): {actual:?}"
        ))
    });
    assert_or_known_failure("tikiwiki", "events", result);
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
    parser.feed(b"! Hello\n\nUnterminated tail");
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
fn tikiwiki_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("tikiwiki", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built = String::from_utf8(tikiwiki::parse(&input).0.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in tikiwiki::tikiwiki_events(&input) {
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
fn tikiwiki_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("tikiwiki", "streaming_writer", check_streaming_writer());
}
