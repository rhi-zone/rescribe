//! Streaming-API cross-checks for xwiki.

use std::borrow::Cow;

use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::Emit as _;
use xwiki::{Block, Event, Inline, OwnedEvent, Params, StreamingParser, Writer};

use crate::common::{find_input, fixtures_root};

/// Name and content of every xwiki fixture's input.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("xwiki");
    let inputs: Vec<_> = std::fs::read_dir(root)
        .expect("fixtures/xwiki dir")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read_to_string(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 20, "found only {} fixtures", inputs.len());
    inputs
}

fn owned_events(input: &str) -> Vec<OwnedEvent> {
    xwiki::events(input).map(Event::into_owned).collect()
}

fn owned(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_owned())
}

fn own(params: &Params) -> Cow<'static, [(String, String)]> {
    Cow::Owned(params.clone())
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
        Block::Heading {
            level,
            inlines: children,
            params,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                params: own(params),
            });
            inlines(children, out);
            out.push(Event::EndHeading);
        }
        Block::Paragraph {
            inlines: children,
            params,
            ..
        } => {
            out.push(Event::StartParagraph {
                params: own(params),
            });
            inlines(children, out);
            out.push(Event::EndParagraph);
        }
        Block::CodeBlock {
            content,
            language,
            params,
            closed,
            ..
        } => out.push(Event::CodeBlock {
            language: language.as_deref().map(owned),
            params: own(params),
            content: owned(content),
            closed: *closed,
        }),
        Block::VerbatimBlock {
            content,
            params,
            closed,
            ..
        } => out.push(Event::VerbatimBlock {
            params: own(params),
            content: owned(content),
            closed: *closed,
        }),
        Block::Table { rows, params, .. } => {
            out.push(Event::StartTable {
                params: own(params),
            });
            for row in rows {
                out.push(Event::StartTableRow {
                    params: own(&row.params),
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell {
                        is_header: cell.is_header,
                        bang: cell.bang,
                        params: own(&cell.params),
                    });
                    inlines(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::List {
            ordered,
            items,
            params,
            ..
        } => {
            out.push(Event::StartList {
                ordered: *ordered,
                params: own(params),
            });
            for item in items {
                out.push(Event::StartListItem {
                    params: own(&item.params),
                });
                blocks(&item.blocks, out);
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::DefinitionList { items, params, .. } => {
            out.push(Event::StartDefinitionList {
                params: own(params),
            });
            for item in items {
                out.push(Event::StartDefinitionItem {
                    is_term: item.is_term,
                    params: own(&item.params),
                });
                blocks(&item.blocks, out);
                out.push(Event::EndDefinitionItem);
            }
            out.push(Event::EndDefinitionList);
        }
        Block::HorizontalRule { params, .. } => out.push(Event::HorizontalRule {
            params: own(params),
        }),
        Block::Blockquote {
            children, params, ..
        } => {
            out.push(Event::StartBlockquote {
                params: own(params),
            });
            blocks(children, out);
            out.push(Event::EndBlockquote);
        }
        Block::Group {
            blocks: children,
            params,
            ..
        } => group(children, params, out),
        Block::MacroBlock {
            name,
            params,
            content,
            closed,
            ..
        } => out.push(Event::MacroBlock {
            name: owned(name),
            params: owned(params),
            content: content.as_deref().map(owned),
            closed: *closed,
        }),
        Block::EmptyLines { count, .. } => out.push(Event::EmptyLines { count: *count }),
    }
}

fn group(children: &[Block], params: &Params, out: &mut Vec<OwnedEvent>) {
    out.push(Event::StartGroup {
        params: own(params),
    });
    blocks(children, out);
    out.push(Event::EndGroup);
}

fn inline(inline: &Inline, out: &mut Vec<OwnedEvent>) {
    let (start, children, end) = match inline {
        Inline::Text(s, _) => return out.push(Event::Text(owned(s))),
        Inline::LineBreak { .. } => return out.push(Event::LineBreak),
        Inline::SoftBreak { .. } => return out.push(Event::SoftBreak),
        Inline::Verbatim {
            content, closed, ..
        } => {
            return out.push(Event::Verbatim {
                content: owned(content),
                closed: *closed,
            });
        }
        Inline::Macro {
            name,
            params,
            content,
            closed,
            ..
        } => {
            return out.push(Event::MacroInline {
                name: owned(name),
                params: owned(params),
                content: content.as_deref().map(owned),
                closed: *closed,
            });
        }
        Inline::Image {
            url,
            alt,
            params,
            freestanding,
            ..
        } => {
            return out.push(Event::InlineImage {
                url: owned(url),
                alt: alt.as_deref().map(owned),
                params: own(params),
                freestanding: *freestanding,
            });
        }
        Inline::CaptionedImage {
            url,
            alt,
            params,
            caption,
            ..
        } => {
            out.push(Event::StartCaptionedImage {
                url: owned(url),
                alt: alt.as_deref().map(owned),
                params: own(params),
            });
            blocks(caption, out);
            return out.push(Event::EndCaptionedImage);
        }
        Inline::Group {
            blocks: children,
            params,
            ..
        } => return group(children, params, out),
        Inline::Bold(ch, _) => (Event::StartBold, ch, Event::EndBold),
        Inline::Italic(ch, _) => (Event::StartItalic, ch, Event::EndItalic),
        Inline::Underline(ch, _) => (Event::StartUnderline, ch, Event::EndUnderline),
        Inline::Strikeout(ch, _) => (Event::StartStrikeout, ch, Event::EndStrikeout),
        Inline::Superscript(ch, _) => (Event::StartSuperscript, ch, Event::EndSuperscript),
        Inline::Subscript(ch, _) => (Event::StartSubscript, ch, Event::EndSubscript),
        Inline::Monospace(ch, _) => (Event::StartMonospace, ch, Event::EndMonospace),
        Inline::Format {
            params, children, ..
        } => (
            Event::StartFormat {
                params: own(params),
            },
            children,
            Event::EndFormat,
        ),
        Inline::Link {
            url,
            label,
            params,
            freestanding,
            ..
        } => (
            Event::StartLink {
                url: owned(url),
                params: own(params),
                freestanding: *freestanding,
            },
            label,
            Event::EndLink,
        ),
    };
    out.push(start);
    inlines(children, out);
    out.push(end);
}

#[test]
fn xwiki_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in inputs() {
        let mut expected = Vec::new();
        blocks(&xwiki::parse(&input).0.blocks, &mut expected);
        assert_eq!(owned_events(&input), expected, "fixture {name}");
    }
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
    parser.feed(b"= Hello =\n\nUnterminated tail");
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
fn xwiki_streaming_parser_matches_events_and_is_incremental() {
    assert_or_known_failure("xwiki", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built = String::from_utf8(xwiki::parse(&input).0.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in xwiki::events(&input) {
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

    // The writer passes output on in blocks of 8 KiB.
    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
    let mut writer = Writer::new(ObservableSink(observed.clone()));
    let mut fed = 0;
    for _ in 0..1000 {
        let text = "Some text of a paragraph";
        writer.write_event(Event::StartParagraph {
            params: Cow::Borrowed(&[]),
        });
        writer.write_event(Event::Text(text.into()));
        writer.write_event(Event::EndParagraph);
        fed += text.len();
        let held = fed.saturating_sub(observed.borrow().len());
        if held > 16 * 1024 {
            return Err(format!("Writer holds {held} bytes back"));
        }
    }
    Ok(())
}

#[test]
fn xwiki_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    assert_or_known_failure("xwiki", "streaming_writer", check_streaming_writer());
}
