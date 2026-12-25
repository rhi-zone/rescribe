//! Streaming-API cross-checks for texinfo.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use std::borrow::Cow;
use texinfo::{Block, Event, Inline, OwnedEvent};

/// The events that `doc` stands for, derived without the crate's own writer or walker.
fn ast_to_events(doc: &texinfo::TexinfoDoc) -> Vec<OwnedEvent> {
    let mut out = Vec::new();
    block_events(&doc.blocks, &mut out);
    out
}

fn own(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_string())
}

fn block_events(blocks: &[Block], out: &mut Vec<OwnedEvent>) {
    for block in blocks {
        match block {
            Block::Heading {
                level,
                kind,
                inlines,
                ..
            } => {
                let (level, kind) = (*level, *kind);
                out.push(Event::StartHeading { level, kind });
                inline_events(inlines, out);
                out.push(Event::EndHeading);
            }
            Block::Paragraph { inlines, .. } => {
                out.push(Event::StartParagraph);
                inline_events(inlines, out);
                out.push(Event::EndParagraph);
            }
            Block::Preformatted { inlines, .. } => {
                out.push(Event::StartPreformatted);
                inline_events(inlines, out);
                out.push(Event::EndPreformatted);
            }
            Block::Environment {
                command,
                argument,
                children,
                ..
            } => {
                out.push(Event::StartEnvironment { command: *command });
                if !argument.is_empty() {
                    out.push(Event::StartArgument);
                    inline_events(argument, out);
                    out.push(Event::EndArgument);
                }
                block_events(children, out);
                out.push(Event::EndEnvironment);
            }
            Block::List {
                ordered,
                marker,
                lead,
                items,
                ..
            } => {
                out.push(Event::StartList {
                    ordered: *ordered,
                    marker: marker.as_deref().map(own),
                });
                block_events(lead, out);
                for item in items {
                    out.push(Event::StartListItem);
                    block_events(&item.children, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::DefinitionList {
                command,
                format,
                lead,
                items,
                ..
            } => {
                out.push(Event::StartDefinitionList {
                    command: *command,
                    format: own(format),
                });
                block_events(lead, out);
                for item in items {
                    out.push(Event::StartDefinitionItem);
                    for term in &item.terms {
                        block_events(&term.before, out);
                        out.push(Event::StartDefinitionTerm { itemx: term.itemx });
                        inline_events(&term.inlines, out);
                        out.push(Event::EndDefinitionTerm);
                    }
                    block_events(&item.children, out);
                    out.push(Event::EndDefinitionItem);
                }
                out.push(Event::EndDefinitionList);
            }
            Block::Table {
                columns,
                lead,
                rows,
                ..
            } => {
                out.push(Event::StartTable {
                    columns: own(columns),
                });
                block_events(lead, out);
                for row in rows {
                    let is_header = row.is_header;
                    out.push(Event::StartTableRow { is_header });
                    for cell in &row.cells {
                        out.push(Event::StartTableCell);
                        block_events(&cell.children, out);
                        out.push(Event::EndTableCell);
                    }
                    out.push(Event::EndTableRow);
                }
                out.push(Event::EndTable);
            }
            Block::MenuEntry {
                name,
                node,
                separator,
                description,
                ..
            } => {
                out.push(Event::StartMenuEntry {
                    name: name.as_deref().map(own),
                    node: own(node),
                    separator: own(separator),
                });
                inline_events(description, out);
                out.push(Event::EndMenuEntry);
            }
            Block::RawBlock {
                command,
                argument,
                content,
                ..
            } => {
                out.push(Event::StartRawBlock {
                    command: *command,
                    argument: own(argument),
                });
                if !content.is_empty() {
                    out.push(Event::RawText(own(content)));
                }
                out.push(Event::EndRawBlock);
            }
            Block::Directive { name, argument, .. } => out.push(Event::Directive {
                name: own(name),
                argument: own(argument),
            }),
            Block::Conditional {
                command, argument, ..
            } => out.push(Event::Conditional {
                command: *command,
                argument: argument.as_deref().map(own),
            }),
            Block::TextLine {
                command, inlines, ..
            } => {
                out.push(Event::StartTextLine {
                    command: own(command),
                });
                inline_events(inlines, out);
                out.push(Event::EndTextLine);
            }
        }
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedEvent>) {
    for inline in inlines {
        match inline {
            Inline::Text(s, _) => out.push(Event::Text(own(s))),
            Inline::Styled {
                style, children, ..
            } => {
                out.push(Event::StartStyled { style: *style });
                inline_events(children, out);
                out.push(Event::EndStyled);
            }
            Inline::Command { command, args, .. } => {
                out.push(Event::StartCommand { command: *command });
                for (n, arg) in args.iter().enumerate() {
                    if n > 0 {
                        out.push(Event::NextArgument);
                    }
                    inline_events(arg, out);
                }
                out.push(Event::EndCommand);
            }
            Inline::Note {
                command, children, ..
            } => {
                out.push(Event::StartNote { command: *command });
                block_events(children, out);
                out.push(Event::EndNote);
            }
            Inline::Accent {
                accent,
                braced,
                children,
                ..
            } => {
                let (accent, braced) = (*accent, *braced);
                out.push(Event::StartAccent { accent, braced });
                inline_events(children, out);
                out.push(Event::EndAccent);
            }
            Inline::Symbol(kind, _) => out.push(Event::Symbol(*kind)),
            Inline::Verb {
                delimiter, content, ..
            } => out.push(Event::Verb {
                delimiter: *delimiter,
                content: own(content),
            }),
            Inline::Raw {
                command, content, ..
            } => out.push(Event::Raw {
                command: *command,
                content: own(content),
            }),
            Inline::Group { children, .. } => {
                out.push(Event::StartGroup);
                inline_events(children, out);
                out.push(Event::EndGroup);
            }
            Inline::Unknown { name, children, .. } => {
                out.push(Event::StartUnknown {
                    name: own(name),
                    braced: children.is_some(),
                });
                if let Some(children) = children {
                    inline_events(children, out);
                    out.push(Event::EndUnknown);
                }
            }
            Inline::Directive { name, argument, .. } => out.push(Event::Directive {
                name: own(name),
                argument: own(argument),
            }),
            Inline::Conditional {
                command, argument, ..
            } => out.push(Event::Conditional {
                command: *command,
                argument: argument.as_deref().map(own),
            }),
            Inline::TextLine {
                command, children, ..
            } => {
                out.push(Event::StartTextLine {
                    command: own(command),
                });
                inline_events(children, out);
                out.push(Event::EndTextLine);
            }
            Inline::LineBreak { .. } => out.push(Event::LineBreak),
            Inline::SoftBreak { .. } => out.push(Event::SoftBreak),
        }
    }
}

/// Join the events of one text: `events()` gives preformatted and raw text line by line.
fn coalesce(events: impl Iterator<Item = OwnedEvent>) -> Vec<OwnedEvent> {
    let mut out: Vec<OwnedEvent> = Vec::new();
    for event in events {
        match (out.last_mut(), event) {
            (Some(Event::Text(last)), Event::Text(more))
            | (Some(Event::RawText(last)), Event::RawText(more)) => last.to_mut().push_str(&more),
            (_, event) => out.push(event),
        }
    }
    out
}

#[test]
fn texinfo_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("texinfo");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/texinfo dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = texinfo::parse(&input);
        let expected = ast_to_events(&doc);
        let actual = coalesce(texinfo::events(&input).map(Event::into_owned));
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
        "expected to check a substantial number of texinfo fixtures, got {checked}"
    );
}

/// `StreamingParser` gives the events of `events()`, however the input is divided.
#[test]
fn texinfo_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("texinfo");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/texinfo dir") {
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
        let bulk: Vec<texinfo::OwnedEvent> =
            texinfo::events(input_str).map(Event::into_owned).collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                texinfo::StreamingParser::new(|e: texinfo::OwnedEvent| streamed.push(e));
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
        checked > 5,
        "expected to check several texinfo fixtures, got {checked}"
    );
    assert_or_known_failure("texinfo", "streaming_parser", result);
}

/// A complete heading reaches the handler before `finish()`, and before what follows it is fed.
#[test]
fn texinfo_streaming_parser_delivers_events_incrementally() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let delivered: Rc<RefCell<Vec<texinfo::OwnedEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&delivered);
    let mut parser = texinfo::StreamingParser::new(move |e| sink.borrow_mut().push(e));

    parser.feed(b"@chapter Hello\n\n");
    if let Err(e) =
        assert_streaming_parser_is_incremental("texinfo", !delivered.borrow().is_empty())
    {
        panic!("{e}");
    }
    assert!(
        delivered
            .borrow()
            .iter()
            .any(|e| matches!(e, texinfo::OwnedEvent::StartHeading { .. }))
    );

    let before = delivered.borrow().len();
    parser.feed(&"word ".repeat(10_000).into_bytes());
    assert_eq!(
        delivered.borrow().len(),
        before,
        "feeding more bytes of a still-incomplete second paragraph must not change what was \
         already delivered for the completed first unit"
    );
    parser.feed(b"\n\n");
    parser.finish();
    assert!(delivered.borrow().len() > before);
}

/// The streaming `Writer` gives the bytes of `emit()`, and passes on some before `finish()`.
#[test]
fn texinfo_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("texinfo");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/texinfo dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _diags) = texinfo::parse(&input);
        let built = texinfo::emit(&doc);

        let mut w = texinfo::Writer::new(Vec::<u8>::new());
        for e in texinfo::events(&input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");
        checked += 1;

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from build() for fixture {name}:\n  build():  \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of texinfo fixtures, got {checked}"
    );

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = texinfo::Writer::new(ObservableSink(observed.clone()));
        w.write_event(texinfo::OwnedEvent::StartHeading {
            level: 1,
            kind: texinfo::HeadingKind::Numbered,
        });
        w.write_event(texinfo::OwnedEvent::Text("Hello".to_string().into()));
        w.write_event(texinfo::OwnedEvent::EndHeading);
        w.write_event(texinfo::OwnedEvent::StartParagraph);
        w.write_event(texinfo::OwnedEvent::Text("World".to_string().into()));
        w.write_event(texinfo::OwnedEvent::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err("Writer wrote nothing to the sink before finish()".to_string());
        }
    }
    assert_or_known_failure("texinfo", "streaming_writer", result);
}
