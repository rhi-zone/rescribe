//! Streaming-API cross-checks for zimwiki.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::Emit;
use zimwiki::{Block, Event, Inline, OwnedEvent, StreamingParser, Writer, ZimwikiDoc};

use crate::common::{find_input, fixtures_root};

/// Name and content of every zimwiki fixture's input.
fn inputs() -> Vec<(String, String)> {
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(fixtures_root().join("zimwiki")).expect("fixtures/zimwiki") {
        let path = entry.unwrap().path();
        if path.is_dir()
            && let Some(input) = find_input(&path)
        {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            inputs.push((name, std::fs::read_to_string(input).expect("read fixture")));
        }
    }
    assert!(inputs.len() > 20, "only {} fixtures", inputs.len());
    inputs
}

/// The events `events()` must produce for `doc`.
fn ast_events(doc: &ZimwikiDoc) -> Vec<OwnedEvent> {
    let mut out = Vec::new();
    for header in &doc.headers {
        out.push(Event::Header {
            name: header.name.clone(),
            value: own(&header.value),
        });
    }
    for block in &doc.blocks {
        block_events(block, &mut out);
    }
    out
}

fn own(text: &str) -> Cow<'static, str> {
    Cow::Owned(text.to_string())
}

fn block_events(block: &Block, out: &mut Vec<OwnedEvent>) {
    match block {
        Block::Paragraph {
            indent, inlines, ..
        } => {
            out.push(Event::StartParagraph { indent: *indent });
            inline_events(inlines, out);
            out.push(Event::EndParagraph);
        }
        Block::Heading { level, inlines, .. } => {
            out.push(Event::StartHeading { level: *level });
            inline_events(inlines, out);
            out.push(Event::EndHeading);
        }
        Block::CodeBlock {
            indent, content, ..
        } => out.push(Event::CodeBlock {
            indent: *indent,
            content: own(content),
        }),
        Block::Object {
            indent,
            object_type,
            params,
            content,
            ..
        } => out.push(Event::Object {
            indent: *indent,
            object_type: own(object_type),
            params: own(params),
            content: own(content),
        }),
        Block::List {
            ordered,
            indent,
            items,
            ..
        } => {
            out.push(Event::StartList {
                ordered: *ordered,
                indent: *indent,
            });
            for item in items {
                out.push(Event::StartListItem {
                    marker: item.marker.clone(),
                });
                for child in &item.children {
                    block_events(child, out);
                }
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::Table { columns, rows, .. } => {
            out.push(Event::StartTable {
                columns: columns.clone(),
            });
            for row in rows {
                out.push(Event::StartTableRow);
                for cell in &row.cells {
                    out.push(Event::StartTableCell);
                    inline_events(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::HorizontalRule { .. } => out.push(Event::HorizontalRule),
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Bold(children, _) => (Event::StartBold, children, Event::EndBold),
            Inline::Italic(children, _) => (Event::StartItalic, children, Event::EndItalic),
            Inline::Underline(children, _) => {
                (Event::StartUnderline, children, Event::EndUnderline)
            }
            Inline::Strikethrough(children, _) => {
                (Event::StartStrikethrough, children, Event::EndStrikethrough)
            }
            Inline::Subscript(children, _) => {
                (Event::StartSubscript, children, Event::EndSubscript)
            }
            Inline::Superscript(children, _) => {
                (Event::StartSuperscript, children, Event::EndSuperscript)
            }
            Inline::Link {
                url,
                children,
                autolink,
                ..
            } => {
                let start = Event::StartLink {
                    url: own(url),
                    autolink: *autolink,
                };
                (start, children, Event::EndLink)
            }
            leaf => {
                out.push(leaf_event(leaf));
                continue;
            }
        };
        out.push(start);
        inline_events(children, out);
        out.push(end);
    }
}

fn leaf_event(inline: &Inline) -> OwnedEvent {
    match inline {
        Inline::Text(text, _) => Event::Text(own(text)),
        Inline::Code(text, _) => Event::InlineCode(own(text)),
        Inline::Image {
            url, options, alt, ..
        } => Event::InlineImage {
            url: own(url),
            options: options.as_deref().map(own),
            alt: alt.as_deref().map(own),
        },
        Inline::Anchor { name, .. } => Event::Anchor { name: own(name) },
        Inline::Tag { name, .. } => Event::Tag { name: own(name) },
        Inline::LineBreak { .. } => Event::LineBreak,
        container => panic!("not a leaf: {container:?}"),
    }
}

#[test]
fn zimwiki_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in inputs() {
        let (doc, _) = zimwiki::parse::parse(&input);
        let events: Vec<_> = zimwiki::events::events(&input).collect();
        assert_eq!(events, ast_events(&doc), "fixture {name}");
    }
}

#[test]
fn zimwiki_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result = Ok(());
    for (name, input) in inputs() {
        let expected: Vec<_> = zimwiki::events::events(&input).collect();
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed: Vec<OwnedEvent> = Vec::new();
            let mut parser = StreamingParser::new(|event| streamed.push(event));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if streamed != expected && result.is_ok() {
                result = Err(format!(
                    "fixture {name}, chunking {chunking}:\n  events():        {expected:?}\n  \
                     StreamingParser: {streamed:?}"
                ));
            }
        }
    }
    assert_or_known_failure("zimwiki", "streaming_parser", result);
}

#[test]
fn zimwiki_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let mut result = Ok(());
    for (name, input) in inputs() {
        let (doc, _) = zimwiki::parse::parse(&input);
        let built = String::from_utf8(doc.emit()).expect("output is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in zimwiki::events::events(&input) {
            writer.write_event(event);
        }
        let streamed = String::from_utf8(writer.finish()).expect("output is UTF-8");
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "fixture {name}:\n  emit():  {built:?}\n  Writer: {streamed:?}"
            ));
        }
    }

    let written = Rc::new(RefCell::new(Vec::new()));
    let mut writer = Writer::new(ObservableSink(written.clone()));
    writer.write_event(Event::StartHeading { level: 1 });
    writer.write_event(Event::Text("Hello".into()));
    writer.write_event(Event::EndHeading);
    if written.borrow().is_empty() && result.is_ok() {
        result = Err("nothing was written before finish()".to_string());
    }
    writer.finish();
    assert_or_known_failure("zimwiki", "streaming_writer", result);
}
