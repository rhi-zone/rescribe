//! dokuwiki: `events()` against the AST, `StreamingParser` against `events()`, and the
//! streaming `Writer` against `emit()`.

use crate::common::{find_input, fixtures_root};
use dokuwiki::{
    Block, DokuwikiDoc, Emit, Event, Image, Inline, LinkLabel, OwnedEvent, StreamingParser, Writer,
};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use std::borrow::Cow;

/// The events `events()` must produce for `doc`.
fn ast_to_events(doc: &DokuwikiDoc) -> Vec<OwnedEvent> {
    let mut out = Vec::new();
    for block in &doc.blocks {
        block_events(block, &mut out);
    }
    out
}

fn own(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_string())
}

fn own_option(s: &Option<String>) -> Option<Cow<'static, str>> {
    s.as_deref().map(own)
}

fn block_events(block: &Block, out: &mut Vec<OwnedEvent>) {
    match block {
        Block::Paragraph { inlines, .. } => {
            out.push(Event::StartParagraph);
            inline_events(inlines, out);
            out.push(Event::EndParagraph);
        }
        Block::Heading { level, text, .. } => {
            out.push(Event::StartHeading { level: *level });
            if !text.is_empty() {
                out.push(Event::Text(own(text)));
            }
            out.push(Event::EndHeading);
        }
        Block::CodeBlock {
            language,
            filename,
            options,
            content,
            ..
        } => out.push(Event::CodeBlock {
            language: own_option(language),
            filename: own_option(filename),
            options: own_option(options),
            content: own(content),
        }),
        Block::FileBlock {
            language,
            filename,
            options,
            content,
            ..
        } => out.push(Event::FileBlock {
            language: own_option(language),
            filename: own_option(filename),
            options: own_option(options),
            content: own(content),
        }),
        Block::Preformatted { content, .. } => out.push(Event::Preformatted {
            content: own(content),
        }),
        Block::Blockquote { children, .. } => {
            out.push(Event::StartBlockquote);
            for child in children {
                block_events(child, out);
            }
            out.push(Event::EndBlockquote);
        }
        Block::List { ordered, items, .. } => {
            out.push(Event::StartList { ordered: *ordered });
            for item in items {
                out.push(Event::StartListItem);
                inline_events(&item.inlines, out);
                for child in &item.children {
                    block_events(child, out);
                }
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::Table { rows, .. } => {
            out.push(Event::StartTable);
            for row in rows {
                out.push(Event::StartTableRow {
                    is_header: row.is_header,
                    closed_by: row.closed_by,
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell {
                        is_header: cell.is_header,
                        align: cell.align,
                        colspan: cell.colspan,
                        continues_above: cell.continues_above,
                    });
                    inline_events(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::HorizontalRule(_) => out.push(Event::HorizontalRule),
        Block::RawBlock {
            format, content, ..
        } => out.push(Event::RawBlock {
            format: own(format),
            content: own(content),
        }),
    }
}

fn image_event(image: &Image) -> OwnedEvent {
    Event::InlineImage {
        url: own(&image.url),
        params: own_option(&image.params),
        alt: own_option(&image.alt),
        align: image.align,
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        let mut format = |start, children: &[Inline], end| {
            out.push(start);
            inline_events(children, out);
            out.push(end);
        };
        let event = match inline {
            Inline::Bold(c, _) => {
                format(Event::StartBold, c, Event::EndBold);
                continue;
            }
            Inline::Italic(c, _) => {
                format(Event::StartItalic, c, Event::EndItalic);
                continue;
            }
            Inline::Underline(c, _) => {
                format(Event::StartUnderline, c, Event::EndUnderline);
                continue;
            }
            Inline::Strikethrough(c, _) => {
                format(Event::StartStrikethrough, c, Event::EndStrikethrough);
                continue;
            }
            Inline::Superscript(c, _) => {
                format(Event::StartSuperscript, c, Event::EndSuperscript);
                continue;
            }
            Inline::Subscript(c, _) => {
                format(Event::StartSubscript, c, Event::EndSubscript);
                continue;
            }
            Inline::Code(c, _) => {
                format(Event::StartCode, c, Event::EndCode);
                continue;
            }
            Inline::Footnote(c, _) => {
                format(Event::StartFootnote, c, Event::EndFootnote);
                continue;
            }
            Inline::Embedded(block) => {
                block_events(block, out);
                continue;
            }
            Inline::Link {
                url, label, syntax, ..
            } => {
                out.push(Event::StartLink {
                    url: own(url),
                    syntax: *syntax,
                });
                match label {
                    Some(LinkLabel::Text(s, _)) => out.push(Event::Text(own(s))),
                    Some(LinkLabel::Image(image)) => out.push(image_event(image)),
                    None => {}
                }
                Event::EndLink
            }
            Inline::Text(s, _) => Event::Text(own(s)),
            Inline::Nowiki { content, tag, .. } => Event::Nowiki {
                content: own(content),
                tag: *tag,
            },
            Inline::Image(image) => image_event(image),
            Inline::LineBreak(_) => Event::LineBreak,
            Inline::SoftBreak(_) => Event::SoftBreak,
            Inline::Entity(s, _) => Event::Entity(own(s)),
            Inline::Smiley(s, _) => Event::Smiley(own(s)),
            Inline::Macro { name, .. } => Event::Macro { name: own(name) },
            Inline::Rss { source, .. } => Event::Rss {
                source: own(source),
            },
            Inline::Raw {
                format, content, ..
            } => Event::RawInline {
                format: own(format),
                content: own(content),
            },
        };
        out.push(event);
    }
}

/// Name and content of every input that is UTF-8.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("dokuwiki");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root).expect("fixtures/dokuwiki dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let bytes = std::fs::read(&input_path).expect("read fixture input");
        if let Ok(input) = String::from_utf8(bytes) {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            out.push((name, input));
        }
    }
    assert!(
        out.len() > 10,
        "expected a substantial number of dokuwiki fixtures, got {}",
        out.len()
    );
    out
}

fn collect_events(input: &str) -> Vec<OwnedEvent> {
    dokuwiki::events(input).map(Event::into_owned).collect()
}

#[test]
fn dokuwiki_events_equals_ast_projection_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let expected = ast_to_events(&dokuwiki::parse(&input).0);
        let actual = collect_events(&input);
        if expected != actual && result.is_ok() {
            result = Err(format!(
                "events() diverged from the AST for fixture {name}:\n  \
                 ast-derived: {expected:?}\n  events():    {actual:?}"
            ));
        }
    }
    assert_or_known_failure("dokuwiki", "events", result);
}

#[test]
fn dokuwiki_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let bulk = collect_events(&input);
        for (chunking_name, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}:\n  events():        {bulk:?}\n  StreamingParser: \
                     {streamed:?}"
                ));
            }
        }
    }

    if result.is_ok() {
        let mut delivered: Vec<OwnedEvent> = Vec::new();
        let mut parser = StreamingParser::new(|e| delivered.push(e));
        parser.feed(b"**Hello**\n\nUnterminated tail with no blank line after it");
        drop(parser);
        if delivered.is_empty() {
            result = Err(
                "StreamingParser delivered no events before finish(), after a complete paragraph"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("dokuwiki", "streaming_parser", result);
}

#[test]
fn dokuwiki_streaming_writer_matches_builder_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let built = String::from_utf8(dokuwiki::parse(&input).0.emit()).expect("emit() is UTF-8");
        let mut writer = Writer::new(Vec::new());
        for event in collect_events(&input) {
            writer.write_event(event);
        }
        let streamed = String::from_utf8(writer.finish()).expect("Writer output is UTF-8");
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "Writer diverged from emit() for fixture {name}:\n  emit(): {built:?}\n  \
                 Writer: {streamed:?}"
            ));
        }
    }

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut writer = Writer::new(ObservableSink(observed.clone()));
        // The writer passes its output on in pieces of a few kilobytes.
        for _ in 0..2000 {
            writer.write_event(Event::StartParagraph);
            writer.write_event(Event::StartBold);
            writer.write_event(Event::Text("Hello".into()));
            writer.write_event(Event::EndBold);
            writer.write_event(Event::EndParagraph);
        }
        let before_finish = observed.borrow().len();
        writer.finish();
        let total = observed.borrow().len();
        if before_finish * 2 < total {
            result = Err(format!(
                "Writer wrote {before_finish} of {total} bytes before finish()"
            ));
        }
    }
    assert_or_known_failure("dokuwiki", "streaming_writer", result);
}
