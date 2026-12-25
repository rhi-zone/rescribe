//! Streaming-API cross-checks for twiki.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};
use twiki::ast::{Block, Inline, TwikiDoc};
use twiki::events::OwnedEvent as Event;

fn ast_events(blocks: &[Block], out: &mut Vec<Event>) {
    for block in blocks {
        match block.clone() {
            Block::Paragraph { inlines, .. } => {
                out.push(Event::StartParagraph);
                inline_events(&inlines, out);
                out.push(Event::EndParagraph);
            }
            Block::Heading {
                level,
                no_toc,
                html,
                inlines,
                ..
            } => {
                out.push(Event::StartHeading {
                    level,
                    no_toc,
                    html,
                });
                inline_events(&inlines, out);
                out.push(Event::EndHeading);
            }
            Block::CodeBlock {
                content,
                tag,
                attrs,
                ..
            } => out.push(Event::CodeBlock {
                content: content.into(),
                tag,
                attrs: attrs.into(),
            }),
            Block::Literal { content, attrs, .. } => out.push(Event::Literal {
                content: content.into(),
                attrs: attrs.into(),
            }),
            Block::Comment { content, .. } => out.push(Event::Comment {
                content: content.into(),
            }),
            Block::HorizontalRule { html, .. } => out.push(Event::HorizontalRule { html }),
            Block::RawBlock { content, .. } => out.push(Event::RawBlock {
                content: content.into(),
            }),
            Block::List { style, items, .. } => {
                out.push(Event::StartList { style });
                for item in items {
                    out.push(Event::StartListItem {
                        number: item.number,
                        icon: item.icon.map(Into::into),
                    });
                    inline_events(&item.inlines, out);
                    ast_events(&item.children, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::DefinitionList { items, .. } => {
                out.push(Event::StartDefinitionList);
                for item in items {
                    out.push(Event::StartDefinitionItem {
                        legacy: item.legacy,
                    });
                    out.push(Event::StartDefinitionTerm);
                    inline_events(&item.term, out);
                    out.push(Event::EndDefinitionTerm);
                    out.push(Event::StartDefinitionDesc);
                    inline_events(&item.desc, out);
                    out.push(Event::EndDefinitionDesc);
                    ast_events(&item.children, out);
                    out.push(Event::EndDefinitionItem);
                }
                out.push(Event::EndDefinitionList);
            }
            Block::Table { rows, .. } => {
                out.push(Event::StartTable);
                for row in rows {
                    out.push(Event::StartTableRow);
                    for cell in row.cells {
                        out.push(Event::StartTableCell {
                            is_header: cell.is_header,
                            align: cell.align,
                            colspan: cell.colspan,
                            continues_above: cell.continues_above,
                        });
                        inline_events(&cell.inlines, out);
                        ast_events(&cell.children, out);
                        out.push(Event::EndTableCell);
                    }
                    out.push(Event::EndTableRow);
                }
                out.push(Event::EndTable);
            }
            Block::Blockquote {
                attrs, children, ..
            } => {
                out.push(Event::StartBlockquote {
                    attrs: attrs.into(),
                });
                ast_events(&children, out);
                out.push(Event::EndBlockquote);
            }
        }
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<Event>) {
    for inline in inlines {
        let event = match inline.clone() {
            Inline::Bold(c, _) => {
                span_events(out, Event::StartBold, &c, Event::EndBold);
                continue;
            }
            Inline::Italic(c, _) => {
                span_events(out, Event::StartItalic, &c, Event::EndItalic);
                continue;
            }
            Inline::BoldItalic(c, _) => {
                span_events(out, Event::StartBoldItalic, &c, Event::EndBoldItalic);
                continue;
            }
            Inline::Strikethrough(c, _) => {
                span_events(out, Event::StartStrikethrough, &c, Event::EndStrikethrough);
                continue;
            }
            Inline::Superscript(c, _) => {
                span_events(out, Event::StartSuperscript, &c, Event::EndSuperscript);
                continue;
            }
            Inline::Subscript(c, _) => {
                span_events(out, Event::StartSubscript, &c, Event::EndSubscript);
                continue;
            }
            Inline::Underline(c, _) => {
                span_events(out, Event::StartUnderline, &c, Event::EndUnderline);
                continue;
            }
            Inline::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                let start = Event::StartElement {
                    tag: tag.into(),
                    attrs: attrs.into(),
                };
                span_events(out, start, &children, Event::EndElement);
                continue;
            }
            Inline::Link { url, label, .. } => {
                span_events(
                    out,
                    Event::StartLink { url: url.into() },
                    &label,
                    Event::EndLink,
                );
                continue;
            }
            Inline::Text(text, _) => Event::Text(text.into()),
            Inline::Escape { source, text, .. } => Event::Escape {
                source: source.into(),
                text: text.into(),
            },
            Inline::SoftBreak { .. } => Event::SoftBreak,
            Inline::LineBreak { html, .. } => Event::LineBreak { html },
            Inline::Code(code, _) => Event::InlineCode(code.into()),
            Inline::BoldCode(code, _) => Event::BoldCode(code.into()),
            Inline::Verbatim {
                content,
                tag,
                attrs,
                ..
            } => Event::Verbatim {
                content: content.into(),
                tag,
                attrs: attrs.into(),
            },
            Inline::Autolink { url, email, .. } => Event::Autolink {
                url: url.into(),
                email,
            },
            Inline::Image {
                url, alt, attrs, ..
            } => Event::Image { url, alt, attrs },
            Inline::RawInline { content, .. } => Event::RawInline {
                content: content.into(),
            },
            Inline::Html { content, .. } => Event::Html {
                content: content.into(),
            },
            Inline::WikiWord { word, .. } => Event::WikiWord { word: word.into() },
            Inline::Anchor { name, .. } => Event::Anchor { name: name.into() },
        };
        out.push(event);
    }
}

fn span_events(out: &mut Vec<Event>, start: Event, children: &[Inline], end: Event) {
    out.push(start);
    inline_events(children, out);
    out.push(end);
}

/// Every fixture's name and input.
fn inputs() -> Vec<(String, Vec<u8>)> {
    let root = fixtures_root().join("twiki");
    let inputs: Vec<_> = std::fs::read_dir(&root)
        .expect("fixtures/twiki dir")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(inputs.len() > 15, "only {} twiki fixtures", inputs.len());
    inputs
}

fn events(input: &[u8]) -> Vec<Event> {
    TwikiDoc::events(input).map(|e| e.into_owned()).collect()
}

#[test]
fn twiki_events_equals_ast_projection_over_all_fixtures() {
    let result = inputs().into_iter().try_for_each(|(name, input)| {
        let mut expected = Vec::new();
        ast_events(&TwikiDoc::parse(&input).0.blocks, &mut expected);
        let actual = events(&input);
        if expected == actual {
            return Ok(());
        }
        Err(format!(
            "events() diverged from the AST projection for fixture {name}:\n  \
             ast-derived: {expected:?}\n  events():    {actual:?}"
        ))
    });
    assert_or_known_failure("twiki", "events", result);
}

#[test]
fn twiki_streaming_parser_matches_events_under_adversarial_chunking() {
    let result = inputs().into_iter().try_for_each(|(name, input)| {
        let bulk = events(&input);
        for (chunking, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser = twiki::StreamingParser::new(|e: Event| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if bulk != streamed {
                return Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under \
                     chunking {chunking}:\n  events():        {bulk:?}\n  \
                     StreamingParser: {streamed:?}"
                ));
            }
        }
        Ok(())
    });
    assert_or_known_failure("twiki", "streaming_parser", result);
}

#[test]
fn twiki_streaming_writer_matches_builder_over_all_fixtures() {
    let result = inputs().into_iter().try_for_each(|(name, input)| {
        let built = TwikiDoc::parse(&input).0.emit();
        let mut writer = twiki::Writer::new(Vec::new());
        for event in TwikiDoc::events(&input) {
            writer.write_event(event);
        }
        let streamed = writer.finish();
        if built == streamed {
            return Ok(());
        }
        Err(format!(
            "streaming Writer diverged from emit() for fixture {name}:\n  emit():   {:?}\n  \
             Writer(): {:?}",
            String::from_utf8_lossy(&built),
            String::from_utf8_lossy(&streamed)
        ))
    });
    let result = result.and_then(|()| {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut writer = twiki::Writer::new(ObservableSink(observed.clone()));
        writer.write_event(Event::StartParagraph);
        writer.write_event(Event::Text("Hello world".into()));
        writer.write_event(Event::EndParagraph);
        let written = observed.borrow().len();
        writer.finish();
        if written > 0 {
            Ok(())
        } else {
            Err("Writer wrote nothing to the sink before finish()".to_string())
        }
    });
    assert_or_known_failure("twiki", "streaming_writer", result);
}
