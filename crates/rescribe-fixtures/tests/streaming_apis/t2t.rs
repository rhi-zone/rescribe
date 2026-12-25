//! Checks that the streaming APIs of `t2t` agree with `parse` and `emit` on every fixture.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Parse};
use t2t::{Block, CommentKind, Event, Inline, OwnedEvent};

fn ast_to_events(doc: &t2t::T2tDoc) -> Vec<OwnedEvent> {
    let mut out = vec![Event::StartDocument];
    if doc.title.is_some() || doc.author.is_some() || doc.date.is_some() {
        out.push(Event::Header {
            title: doc.title.clone(),
            author: doc.author.clone(),
            date: doc.date.clone(),
        });
    }
    block_events(&doc.blocks, &mut out);
    out.push(Event::EndDocument);
    out
}

fn comment(content: &str, kind: CommentKind) -> OwnedEvent {
    Event::Comment {
        content: content.to_string().into(),
        kind,
    }
}

fn block_events(blocks: &[Block], out: &mut Vec<OwnedEvent>) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } => {
                out.push(Event::StartParagraph);
                inline_events(inlines, out);
                out.push(Event::EndParagraph);
            }
            Block::Heading {
                level,
                numbered,
                label,
                inlines,
                ..
            } => {
                out.push(Event::StartHeading {
                    level: *level,
                    numbered: *numbered,
                    label: label.clone().map(Into::into),
                });
                inline_events(inlines, out);
                out.push(Event::EndHeading);
            }
            Block::CodeBlock {
                content, one_line, ..
            } => out.push(Event::CodeBlock {
                content: content.clone().into(),
                one_line: *one_line,
            }),
            Block::RawBlock {
                content, one_line, ..
            } => out.push(Event::RawBlock {
                content: content.clone().into(),
                one_line: *one_line,
            }),
            Block::TaggedBlock {
                content, one_line, ..
            } => out.push(Event::TaggedBlock {
                content: content.clone().into(),
                one_line: *one_line,
            }),
            Block::Blockquote { children, .. } => {
                out.push(Event::StartBlockquote);
                block_events(children, out);
                out.push(Event::EndBlockquote);
            }
            Block::List { ordered, items, .. } => {
                out.push(Event::StartList { ordered: *ordered });
                for item in items {
                    out.push(Event::StartListItem);
                    block_events(item, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::Table { rows, centered, .. } => {
                out.push(Event::StartTable {
                    centered: *centered,
                });
                for row in rows {
                    out.push(Event::StartTableRow {
                        header: row.is_header,
                        border: row.border,
                    });
                    for cell in &row.cells {
                        out.push(Event::StartTableCell {
                            align: cell.align,
                            colspan: cell.colspan,
                        });
                        inline_events(&cell.inlines, out);
                        out.push(Event::EndTableCell);
                    }
                    out.push(Event::EndTableRow);
                    out.extend(row.comments.iter().map(|c| comment(&c.content, c.kind)));
                }
                out.push(Event::EndTable);
            }
            Block::HorizontalRule { marks, .. } => out.push(Event::HorizontalRule {
                marks: marks.clone().into(),
            }),
            Block::DefinitionList { items, .. } => {
                out.push(Event::StartDefinitionList);
                for (term, description) in items {
                    out.push(Event::StartDefinitionTerm);
                    inline_events(term, out);
                    out.push(Event::EndDefinitionTerm);
                    out.push(Event::StartDefinitionDesc);
                    block_events(description, out);
                    out.push(Event::EndDefinitionDesc);
                }
                out.push(Event::EndDefinitionList);
            }
            Block::Comment { content, kind, .. } => out.push(comment(content, *kind)),
        }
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
            Inline::Link {
                url,
                children,
                bare,
                ..
            } => {
                let start = Event::StartLink {
                    url: url.clone().into(),
                    bare: *bare,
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
        Inline::Text(s, _) => Event::Text(s.clone().into()),
        Inline::Code(s, _) => Event::Code(s.clone().into()),
        Inline::Verbatim(s, _) => Event::Verbatim(s.clone().into()),
        Inline::Tagged(s, _) => Event::Tagged(s.clone().into()),
        Inline::Macro(s, _) => Event::Macro(s.clone().into()),
        Inline::Image { url, .. } => Event::Image {
            src: url.clone().into(),
        },
        Inline::LineBreak(_) => Event::LineBreak,
        Inline::SoftBreak(_) => Event::SoftBreak,
        Inline::Comment { content, kind, .. } => comment(content, *kind),
        Inline::RawArea {
            content, one_line, ..
        } => Event::RawBlock {
            content: content.clone().into(),
            one_line: *one_line,
        },
        Inline::TaggedArea {
            content, one_line, ..
        } => Event::TaggedBlock {
            content: content.clone().into(),
            one_line: *one_line,
        },
        Inline::Bold(..)
        | Inline::Italic(..)
        | Inline::Underline(..)
        | Inline::Strikethrough(..)
        | Inline::Link { .. } => unreachable!("handled by inline_events"),
    }
}

#[test]
fn t2t_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("t2t");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/t2t dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = t2t::T2tDoc::parse(input.as_bytes());
        let expected = ast_to_events(&doc);
        let actual: Vec<_> = t2t::events(&input).map(Event::into_owned).collect();
        assert_eq!(
            expected,
            actual,
            "events() diverged from the AST projection for fixture {}",
            path.display()
        );
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of t2t fixtures, got {checked}"
    );
}

#[test]
fn t2t_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("t2t");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/t2t dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let Ok(input_str) = std::str::from_utf8(&input) else {
            continue;
        };
        let bulk: Vec<OwnedEvent> = t2t::events(input_str).map(Event::into_owned).collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser = t2t::batch::StreamingParser::new(|e: OwnedEvent| {
                streamed.push(e);
            });
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}"
                ));
            }
        }
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of t2t fixtures, got {checked}"
    );
    assert_or_known_failure("t2t", "streaming_parser", result);
}

#[test]
fn t2t_streaming_writer_matches_builder_over_all_fixtures() {
    let root = fixtures_root().join("t2t");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/t2t dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = t2t::T2tDoc::parse(input.as_bytes());
        let built = String::from_utf8(doc.emit()).expect("emit output is UTF-8");

        let mut w = t2t::writer::Writer::new(Vec::<u8>::new());
        for e in t2t::events(&input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from build() for fixture {name}:\n  build():  \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of t2t fixtures, got {checked}"
    );

    // The same bytes in the end don't show that they were written as the events came in.
    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = t2t::writer::Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text("Hello world".to_string().into()));
        w.write_event(Event::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote nothing to the sink between a complete paragraph and finish()"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("t2t", "streaming_writer", result);
}
