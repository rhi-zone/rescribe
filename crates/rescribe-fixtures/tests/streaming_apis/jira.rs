//! Cross-checks between the APIs of jira-fmt over all jira fixtures.

use crate::common::{find_input, fixtures_root};
use jira_fmt::{Block, Event, Inline, JiraDoc, OwnedEvent, StreamingParser, Writer, events_str};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Parse};

/// The events that `events()` must produce for `doc`, derived from the AST independently of the
/// crate.
fn ast_to_events(doc: &JiraDoc) -> Vec<OwnedEvent> {
    let mut out = Vec::new();
    block_events(&doc.blocks, &mut out);
    out
}

fn block_events(blocks: &[Block], out: &mut Vec<OwnedEvent>) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } => {
                out.push(Event::StartParagraph);
                inline_events(inlines, out);
                out.push(Event::EndParagraph);
            }
            Block::Heading { level, inlines, .. } => {
                out.push(Event::StartHeading { level: *level });
                inline_events(inlines, out);
                out.push(Event::EndHeading);
            }
            Block::QuoteLine { inlines, .. } => {
                out.push(Event::StartQuoteLine);
                inline_events(inlines, out);
                out.push(Event::EndQuoteLine);
            }
            Block::CodeBlock {
                content,
                language,
                params,
                ..
            } => out.push(Event::CodeBlock {
                language: language.clone(),
                params: params.clone(),
                content: content.clone().into(),
            }),
            Block::Noformat {
                content, params, ..
            } => out.push(Event::Noformat {
                params: params.clone(),
                content: content.clone().into(),
            }),
            Block::Blockquote {
                params, children, ..
            } => {
                out.push(Event::StartBlockquote {
                    params: params.clone(),
                });
                block_events(children, out);
                out.push(Event::EndBlockquote);
            }
            Block::Panel {
                title,
                params,
                children,
                ..
            } => {
                out.push(Event::StartPanel {
                    title: title.clone(),
                    params: params.clone(),
                });
                block_events(children, out);
                out.push(Event::EndPanel);
            }
            Block::List { marker, items, .. } => {
                out.push(Event::StartList { marker: *marker });
                for item in items {
                    out.push(Event::StartListItem);
                    block_events(&item.children, out);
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
                        block_events(&cell.children, out);
                        out.push(Event::EndTableCell);
                    }
                    out.push(Event::EndTableRow);
                }
                out.push(Event::EndTable);
            }
            Block::HorizontalRule { .. } => out.push(Event::HorizontalRule),
        }
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Text(s, _) => {
                out.push(Event::Text(s.clone().into()));
                continue;
            }
            Inline::Code(s, _) => {
                out.push(Event::InlineCode(s.clone().into()));
                continue;
            }
            Inline::Image {
                url, attributes, ..
            } => {
                out.push(Event::InlineImage {
                    url: url.clone().into(),
                    attributes: attributes.clone(),
                });
                continue;
            }
            Inline::Mention(s, _) => {
                out.push(Event::Mention(s.clone().into()));
                continue;
            }
            Inline::Anchor(s, _) => {
                out.push(Event::Anchor(s.clone().into()));
                continue;
            }
            Inline::Emoticon(s, _) => {
                out.push(Event::Emoticon(s.clone().into()));
                continue;
            }
            Inline::Entity(s, _) => {
                out.push(Event::Entity(s.clone().into()));
                continue;
            }
            Inline::Macro(s, _) => {
                out.push(Event::Macro(s.clone().into()));
                continue;
            }
            Inline::LineBreak(_) => {
                out.push(Event::LineBreak);
                continue;
            }
            Inline::Newline(_) => {
                out.push(Event::Newline);
                continue;
            }
            Inline::EnDash(_) => {
                out.push(Event::EnDash);
                continue;
            }
            Inline::EmDash(_) => {
                out.push(Event::EmDash);
                continue;
            }
            Inline::Bold(c, _) => (Event::StartBold, c, Event::EndBold),
            Inline::Italic(c, _) => (Event::StartItalic, c, Event::EndItalic),
            Inline::Underline(c, _) => (Event::StartUnderline, c, Event::EndUnderline),
            Inline::Strikethrough(c, _) => (Event::StartStrikethrough, c, Event::EndStrikethrough),
            Inline::Superscript(c, _) => (Event::StartSuperscript, c, Event::EndSuperscript),
            Inline::Subscript(c, _) => (Event::StartSubscript, c, Event::EndSubscript),
            Inline::Citation(c, _) => (Event::StartCitation, c, Event::EndCitation),
            Inline::Link {
                url,
                title,
                form,
                children,
                ..
            } => {
                let start = Event::StartLink {
                    url: url.clone().into(),
                    title: title.clone().map(Into::into),
                    form: *form,
                };
                (start, children, Event::EndLink)
            }
            Inline::ColorSpan {
                color, children, ..
            } => {
                let start = Event::StartColorSpan {
                    color: color.clone().into(),
                };
                (start, children, Event::EndColorSpan)
            }
        };
        out.push(start);
        inline_events(children, out);
        out.push(end);
    }
}

/// Name and input of every jira fixture.
fn inputs() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(fixtures_root().join("jira")).expect("fixtures/jira dir") {
        let path = entry.unwrap().path();
        if let Some(input) = path.is_dir().then(|| find_input(&path)).flatten() {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            out.push((name, std::fs::read_to_string(input).expect("read input")));
        }
    }
    assert!(out.len() > 10, "found only {} jira fixtures", out.len());
    out
}

#[test]
fn jira_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().iter().try_for_each(|(name, input)| {
        let (doc, _) = JiraDoc::parse(input.as_bytes());
        let expected = ast_to_events(&doc);
        let actual: Vec<_> = events_str(input).collect();
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() diverged from the AST projection for fixture {name}:\n  \
             ast-derived: {expected:?}\n  events():    {actual:?}"
        ))
    });
    assert_or_known_failure("jira", "events", result);
}

#[test]
fn jira_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result = inputs().iter().try_for_each(|(name, input)| {
        let bulk: Vec<OwnedEvent> = events_str(input).map(Event::into_owned).collect();
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed {
                return Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking}:\n  events():        {bulk:?}\n  StreamingParser: {streamed:?}"
                ));
            }
        }
        Ok(())
    });

    if result.is_ok() {
        let mut delivered = 0;
        let mut parser = StreamingParser::new(|_: OwnedEvent| delivered += 1);
        parser.feed(b"*Hello*\n\nUnterminated tail with no blank line after it");
        drop(parser);
        if delivered == 0 {
            result = Err("no events before finish() for a complete paragraph".to_string());
        }
    }
    assert_or_known_failure("jira", "streaming_parser", result);
}

#[test]
fn jira_streaming_writer_matches_builder_over_all_fixtures() {
    let mut result = inputs().iter().try_for_each(|(name, input)| {
        let (doc, _) = JiraDoc::parse(input.as_bytes());
        let built = String::from_utf8(doc.emit()).expect("emit produces UTF-8");
        let mut w = Writer::new(Vec::<u8>::new());
        for e in events_str(input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");
        if built == streamed {
            return Ok(());
        }
        Err(format!(
            "streaming Writer diverged from emit() for fixture {name}:\n  emit():   {built:?}\n  \
             streamed: {streamed:?}"
        ))
    });

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartParagraph);
        w.write_event(Event::StartBold);
        w.write_event(Event::Text("Hello".into()));
        w.write_event(Event::EndBold);
        w.write_event(Event::EndParagraph);
        let before_finish = observed.borrow().len();
        let _ = w.finish();
        if before_finish == 0 {
            result = Err("no bytes reached the sink before finish()".to_string());
        }
    }
    assert_or_known_failure("jira", "streaming_writer", result);
}
