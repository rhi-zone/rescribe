//! Streaming-API cross-checks for haddock.

use crate::common::{find_input, fixtures_root};
use haddock_fmt::{Block, Event, HaddockDoc, Inline, OwnedEvent, TableRow};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

fn haddock_ast_to_events(doc: &HaddockDoc) -> Vec<OwnedEvent> {
    let mut out = Vec::new();
    haddock_blocks_events(&doc.blocks, &mut out);
    out
}

fn haddock_blocks_events(blocks: &[Block], out: &mut Vec<OwnedEvent>) {
    for block in blocks {
        haddock_block_events(block, out);
    }
}

fn haddock_block_events(block: &Block, out: &mut Vec<OwnedEvent>) {
    match block {
        Block::Heading { level, inlines, .. } => {
            out.push(Event::StartHeading { level: *level });
            haddock_inlines_events(inlines, out);
            out.push(Event::EndHeading);
        }
        Block::Paragraph { inlines, .. } => {
            out.push(Event::StartParagraph);
            haddock_inlines_events(inlines, out);
            out.push(Event::EndParagraph);
        }
        Block::CodeBlock { content, .. } => out.push(Event::CodeBlock {
            content: content.clone().into(),
        }),
        Block::AtCodeBlock {
            inlines, fenced, ..
        } => {
            out.push(Event::StartAtCodeBlock { fenced: *fenced });
            haddock_inlines_events(inlines, out);
            out.push(Event::EndAtCodeBlock);
        }
        Block::UnorderedList { items, .. } | Block::OrderedList { items, .. } => {
            let ordered = matches!(block, Block::OrderedList { .. });
            out.push(if ordered {
                Event::StartOrderedList
            } else {
                Event::StartUnorderedList
            });
            for item in items {
                out.push(Event::StartListItem {
                    marker: item.marker.clone(),
                });
                haddock_blocks_events(&item.blocks, out);
                out.push(Event::EndListItem);
            }
            out.push(if ordered {
                Event::EndOrderedList
            } else {
                Event::EndUnorderedList
            });
        }
        Block::DefinitionList { items, .. } => {
            out.push(Event::StartDefinitionList);
            for item in items {
                out.push(Event::StartDefinitionTerm { colon: item.colon });
                haddock_inlines_events(&item.term, out);
                out.push(Event::EndDefinitionTerm);
                out.push(Event::StartDefinitionDesc);
                haddock_blocks_events(&item.blocks, out);
                out.push(Event::EndDefinitionDesc);
            }
            out.push(Event::EndDefinitionList);
        }
        Block::DocTest {
            expression, result, ..
        } => out.push(Event::DocTest {
            expression: expression.clone().into(),
            result: result.clone().map(Into::into),
        }),
        Block::Property { content, .. } => out.push(Event::Property {
            content: content.clone().into(),
        }),
        Block::Since { version, .. } => out.push(Event::Since {
            version: version.clone().into(),
        }),
        Block::Table { header, body, .. } => {
            out.push(Event::StartTable);
            haddock_rows_events(header, true, out);
            haddock_rows_events(body, false, out);
            out.push(Event::EndTable);
        }
    }
}

fn haddock_rows_events(rows: &[TableRow], header: bool, out: &mut Vec<OwnedEvent>) {
    for row in rows {
        out.push(Event::StartTableRow { header });
        for cell in &row.cells {
            out.push(Event::StartTableCell {
                colspan: cell.colspan,
                rowspan: cell.rowspan,
            });
            haddock_inlines_events(&cell.inlines, out);
            out.push(Event::EndTableCell);
        }
        out.push(Event::EndTableRow);
    }
}

fn haddock_inlines_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        let (start, children, end) = match inline {
            Inline::Text(s, _) => {
                out.push(Event::Text(s.clone().into()));
                continue;
            }
            Inline::Identifier {
                namespace,
                open,
                name,
                close,
                ..
            } => {
                out.push(Event::Identifier {
                    namespace: *namespace,
                    open: *open,
                    name: name.clone().into(),
                    close: *close,
                });
                continue;
            }
            Inline::Anchor(name, _) => {
                out.push(Event::Anchor(name.clone().into()));
                continue;
            }
            Inline::MathInline(tex, _) => {
                out.push(Event::MathInline(tex.clone().into()));
                continue;
            }
            Inline::MathDisplay(tex, _) => {
                out.push(Event::MathDisplay(tex.clone().into()));
                continue;
            }
            Inline::Code(children, _) => (Event::StartCode, &children[..], Event::EndCode),
            Inline::Strong(children, _) => (Event::StartStrong, &children[..], Event::EndStrong),
            Inline::Emphasis(children, _) => {
                (Event::StartEmphasis, &children[..], Event::EndEmphasis)
            }
            Inline::ModuleLink { module, label, .. } => (
                Event::StartModuleLink {
                    module: module.clone().into(),
                    labeled: label.is_some(),
                },
                label.as_deref().unwrap_or_default(),
                Event::EndModuleLink,
            ),
            Inline::Link {
                url, label, syntax, ..
            } => (
                Event::StartLink {
                    url: url.clone().into(),
                    syntax: *syntax,
                },
                &label[..],
                Event::EndLink,
            ),
            Inline::Image {
                url, alt, syntax, ..
            } => (
                Event::StartImage {
                    url: url.clone().into(),
                    syntax: *syntax,
                },
                &alt[..],
                Event::EndImage,
            ),
        };
        out.push(start);
        haddock_inlines_events(children, out);
        out.push(end);
    }
}

#[test]
fn haddock_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("haddock");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/haddock dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = haddock_fmt::parse(&input);
        let expected = haddock_ast_to_events(&doc);
        let actual: Vec<_> = haddock_fmt::events(&input)
            .map(|e| e.into_owned())
            .collect();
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
        "expected to check a substantial number of haddock fixtures, got {checked}"
    );
}

#[test]
fn haddock_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("haddock");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/haddock dir") {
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
        let bulk: Vec<haddock_fmt::OwnedEvent> = haddock_fmt::events(input_str)
            .map(|e| e.into_owned())
            .collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                haddock_fmt::batch::StreamingParser::new(|e: haddock_fmt::OwnedEvent| {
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
        "expected to check a substantial number of haddock fixtures, got {checked}"
    );
    assert_or_known_failure("haddock", "streaming_parser", result);
}

#[test]
fn haddock_streaming_writer_matches_builder_over_all_fixtures() {
    let root = fixtures_root().join("haddock");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/haddock dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = haddock_fmt::parse(&input);
        let built = haddock_fmt::build(&doc);

        let mut w = haddock_fmt::Writer::new(Vec::<u8>::new());
        for e in haddock_fmt::events(&input) {
            w.write_event(e.into_owned());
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
        "expected to check a substantial number of haddock fixtures, got {checked}"
    );

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = haddock_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartParagraph);
        w.write_event(Event::Text("Hello world".to_string().into()));
        w.write_event(Event::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err("Writer wrote nothing before finish()".to_string());
        }
    }
    assert_or_known_failure("haddock", "streaming_writer", result);
}
