//! Streaming-API cross-checks for vimwiki; `common.rs` has the shared helpers.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::Emit;
use vimwiki_fmt::OwnedEvent;

/// Name and content of every vimwiki fixture.
fn inputs() -> Vec<(String, String)> {
    let root = fixtures_root().join("vimwiki");
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(&root).expect("fixtures/vimwiki dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        if let Some(input) = find_input(&path) {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let input = std::fs::read_to_string(input).expect("read fixture input");
            inputs.push((name, input));
        }
    }
    assert!(
        inputs.len() > 15,
        "expected a substantial number of vimwiki fixtures, got {}",
        inputs.len()
    );
    inputs
}

fn events_of(input: &str) -> Vec<OwnedEvent> {
    vimwiki_fmt::events::events(input)
        .map(|e| e.into_owned())
        .collect()
}

mod vimwiki_events_check {
    use super::{assert_or_known_failure, events_of, inputs};
    use std::borrow::Cow;
    use vimwiki_fmt::OwnedEvent as Event;
    use vimwiki_fmt::ast::{Block, CommentStyle, Inline, PlaceholderKind, TableRow, VimwikiDoc};

    fn own(s: &str) -> Cow<'static, str> {
        Cow::Owned(s.to_string())
    }

    fn own_option(s: &Option<String>) -> Option<Cow<'static, str>> {
        s.as_deref().map(own)
    }

    fn ast_to_events(doc: &VimwikiDoc) -> Vec<Event> {
        let mut out = Vec::new();
        blocks(&doc.blocks, &mut out);
        out
    }

    fn comment(style: CommentStyle, text: &str, out: &mut Vec<Event>) {
        out.push(Event::StartComment { style });
        out.extend(text.split('\n').map(|line| Event::CommentLine(own(line))));
        out.push(Event::EndComment);
    }

    fn placeholder(kind: PlaceholderKind, value: &Option<String>, out: &mut Vec<Event>) {
        out.push(Event::Placeholder {
            kind,
            value: own_option(value),
        });
    }

    fn blocks(blocks: &[Block], out: &mut Vec<Event>) {
        for b in blocks {
            block(b, out);
        }
    }

    fn block(b: &Block, out: &mut Vec<Event>) {
        match b {
            Block::Paragraph { inlines: i, .. } => {
                out.push(Event::StartParagraph);
                inlines(i, out);
                out.push(Event::EndParagraph);
            }
            Block::Heading {
                level,
                centered,
                inlines: i,
                ..
            } => {
                out.push(Event::StartHeading {
                    level: *level,
                    centered: *centered,
                });
                inlines(i, out);
                out.push(Event::EndHeading);
            }
            Block::CodeBlock {
                attributes,
                content,
                ..
            } => {
                out.push(Event::StartCodeBlock {
                    attributes: own_option(attributes),
                });
                out.extend(
                    content
                        .split_terminator('\n')
                        .map(|l| Event::CodeLine(own(l))),
                );
                out.push(Event::EndCodeBlock);
            }
            Block::MathBlock {
                environment,
                content,
                ..
            } => {
                out.push(Event::StartMathBlock {
                    environment: own_option(environment),
                });
                out.extend(
                    content
                        .split_terminator('\n')
                        .map(|l| Event::MathLine(own(l))),
                );
                out.push(Event::EndMathBlock);
            }
            Block::Blockquote {
                style, blocks: b, ..
            } => {
                out.push(Event::StartBlockquote { style: *style });
                blocks(b, out);
                out.push(Event::EndBlockquote);
            }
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
                        marker: own(&item.marker),
                        checkbox: item.checkbox,
                    });
                    blocks(&item.blocks, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::Table { centered, rows, .. } => {
                out.push(Event::StartTable {
                    centered: *centered,
                });
                for row in rows {
                    table_row(row, out);
                }
                out.push(Event::EndTable);
            }
            Block::HorizontalRule { .. } => out.push(Event::HorizontalRule),
            Block::DefinitionList { items, .. } => {
                out.push(Event::StartDefinitionList);
                for item in items {
                    if !item.term.is_empty() {
                        out.push(Event::StartDefinitionTerm);
                        inlines(&item.term, out);
                        out.push(Event::EndDefinitionTerm);
                    }
                    for definition in &item.definitions {
                        out.push(Event::StartDefinitionDesc {
                            on_term_line: definition.on_term_line,
                        });
                        inlines(&definition.inlines, out);
                        out.push(Event::EndDefinitionDesc);
                    }
                }
                out.push(Event::EndDefinitionList);
            }
            Block::Placeholder { kind, value, .. } => placeholder(*kind, value, out),
            Block::PlainHtml { html, .. } => out.push(Event::PlainHtml(own(html))),
            Block::Comment { style, text, .. } => comment(*style, text, out),
        }
    }

    fn table_row(row: &TableRow, out: &mut Vec<Event>) {
        match row {
            TableRow::Cells { cells, .. } => {
                out.push(Event::StartTableRow);
                for cell in cells {
                    out.push(Event::StartTableCell { kind: cell.kind });
                    inlines(&cell.inlines, out);
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            TableRow::Separator { columns, .. } => {
                out.push(Event::TableSeparator(columns.clone()));
            }
            TableRow::Comment { style, text, .. } => comment(*style, text, out),
            TableRow::Placeholder { kind, value, .. } => placeholder(*kind, value, out),
        }
    }

    fn styled(start: Event, children: &[Inline], end: Event, out: &mut Vec<Event>) {
        out.push(start);
        inlines(children, out);
        out.push(end);
    }

    fn inlines(inlines: &[Inline], out: &mut Vec<Event>) {
        for i in inlines {
            inline(i, out);
        }
    }

    fn inline(i: &Inline, out: &mut Vec<Event>) {
        match i {
            Inline::Text(s, _) => out.push(Event::Text(own(s))),
            Inline::SoftBreak(_) => out.push(Event::SoftBreak),
            Inline::Bold(c, _) => styled(Event::StartBold, c, Event::EndBold, out),
            Inline::Italic(c, _) => styled(Event::StartItalic, c, Event::EndItalic, out),
            Inline::Strikethrough(c, _) => {
                styled(Event::StartStrikethrough, c, Event::EndStrikethrough, out);
            }
            Inline::Superscript(c, _) => {
                styled(Event::StartSuperscript, c, Event::EndSuperscript, out);
            }
            Inline::Subscript(c, _) => {
                styled(Event::StartSubscript, c, Event::EndSubscript, out);
            }
            Inline::Code(code, delimiter, _) => out.push(Event::InlineCode {
                code: own(code),
                delimiter: *delimiter,
            }),
            Inline::Math(math, _) => out.push(Event::InlineMath(own(math))),
            Inline::Link {
                url, description, ..
            } => styled(
                Event::StartLink {
                    url: own(url),
                    described: description.is_some(),
                },
                description.as_deref().unwrap_or_default(),
                Event::EndLink,
                out,
            ),
            Inline::Image {
                url, alt, style, ..
            } => out.push(Event::InlineImage {
                url: own(url),
                alt: own_option(alt),
                style: own_option(style),
            }),
            Inline::Url(url, _) => out.push(Event::Url(own(url))),
            Inline::Tags(tags, _) => out.push(Event::Tags(Cow::Owned(tags.join(":")))),
            Inline::Html(tag, _) => out.push(Event::InlineHtml(own(tag))),
            Inline::Keyword(word, _) => out.push(Event::Keyword(own(word))),
            Inline::Comment { style, text, .. } => comment(*style, text, out),
            Inline::Placeholder { kind, value, .. } => placeholder(*kind, value, out),
        }
    }

    #[test]
    fn vimwiki_events_equals_ast_projection_over_all_fixtures() {
        let mut result: Result<(), String> = Ok(());
        for (name, input) in inputs() {
            let (doc, _) = vimwiki_fmt::parse::parse(&input);
            let expected = ast_to_events(&doc);
            let actual = events_of(&input);
            if expected != actual && result.is_ok() {
                result = Err(format!(
                    "events() diverged from the AST projection for fixture {name}:\n  \
                     ast-derived: {expected:?}\n  events():    {actual:?}"
                ));
            }
        }
        assert_or_known_failure("vimwiki", "events", result);
    }
}

/// `StreamingParser` must deliver the events of `events()` however the input is cut, including
/// inside a UTF-8 character.
#[test]
fn vimwiki_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let bulk = events_of(&input);
        for (chunking_name, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = vimwiki_fmt::StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if bulk != streamed {
                if result.is_ok() {
                    result = Err(format!(
                        "StreamingParser diverged from events() for fixture {name} under \
                         chunking {chunking_name}:\n  events():         {bulk:?}\n  \
                         StreamingParser: {streamed:?}"
                    ));
                }
                break;
            }
        }
    }
    assert_or_known_failure("vimwiki", "streaming_parser", result);
}

/// The streaming `Writer` driven with `events()` must reproduce what `emit()` prints for the AST,
/// and must write a finished paragraph before `finish()`.
#[test]
fn vimwiki_streaming_writer_matches_builder_over_all_fixtures() {
    let mut result: Result<(), String> = Ok(());
    for (name, input) in inputs() {
        let (doc, _) = vimwiki_fmt::parse::parse(&input);
        let built = String::from_utf8(doc.emit()).expect("vimwiki emit output is UTF-8");

        let mut w = vimwiki_fmt::Writer::new(Vec::<u8>::new());
        for e in vimwiki_fmt::events::events(&input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():   \
                 {built:?}\n  Writer(): {streamed:?}"
            ));
        }
    }

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = vimwiki_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(OwnedEvent::StartParagraph);
        w.write_event(OwnedEvent::Text("Hello world".into()));
        w.write_event(OwnedEvent::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote nothing to the sink after a complete paragraph and before finish()"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("vimwiki", "streaming_writer", result);
}
