//! Checks of rtf-fmt's streaming APIs over all rtf fixtures: `events()`
//! against the tree, `StreamingParser` against `events()`, and the event writer
//! against `emit()`.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::{Emit, Events, Parse};

fn rtf_ast_to_events(doc: &rtf_fmt::RtfDoc) -> Vec<rtf_fmt::OwnedEvent> {
    let mut out = vec![rtf_fmt::Event::StartDocument {
        fonts: doc.font_table.clone(),
        colors: doc.color_table.clone(),
        prolog: doc.prolog.clone(),
    }];
    for b in &doc.blocks {
        rtf_block_events(b, &mut out);
    }
    out.push(rtf_fmt::Event::EndDocument);
    out
}

fn rtf_block_events(b: &rtf_fmt::Block, out: &mut Vec<rtf_fmt::OwnedEvent>) {
    use rtf_fmt::Block;
    use rtf_fmt::Event;
    match b {
        Block::Paragraph {
            inlines,
            align,
            para_props,
            ..
        } => {
            out.push(Event::StartParagraph {
                align: *align,
                para_props: para_props.clone().into(),
            });
            rtf_inline_events(inlines, out);
            out.push(Event::EndParagraph);
        }
        Block::Heading {
            level,
            inlines,
            align,
            para_props,
            ..
        } => {
            out.push(Event::StartHeading {
                level: *level,
                align: *align,
                para_props: para_props.clone().into(),
            });
            rtf_inline_events(inlines, out);
            out.push(Event::EndHeading);
        }
        Block::List { ordered, items, .. } => {
            out.push(Event::StartList { ordered: *ordered });
            for item in items {
                out.push(Event::StartListItem);
                for c in item {
                    rtf_block_events(c, out);
                }
                out.push(Event::EndListItem);
            }
            out.push(Event::EndList);
        }
        Block::Table { rows, .. } => {
            out.push(Event::StartTable);
            for row in rows {
                out.push(Event::StartTableRow {
                    props: row.props.clone().into(),
                });
                for cell in &row.cells {
                    out.push(Event::StartTableCell);
                    for c in &cell.blocks {
                        rtf_block_events(c, out);
                    }
                    out.push(Event::EndTableCell);
                }
                out.push(Event::EndTableRow);
            }
            out.push(Event::EndTable);
        }
        Block::Raw { rtf, .. } => out.push(Event::RawBlock(rtf.clone().into())),
    }
}

fn rtf_inline_events(inlines: &[rtf_fmt::Inline], out: &mut Vec<rtf_fmt::OwnedEvent>) {
    use rtf_fmt::Event;
    use rtf_fmt::Inline;
    for i in inlines {
        match i {
            Inline::Text { text, .. } => out.push(Event::Text(text.clone().into())),
            Inline::LineBreak { .. } => out.push(Event::LineBreak),
            Inline::Raw { rtf, .. } => out.push(Event::RawInline(rtf.clone().into())),
            Inline::Bold { children, .. } => {
                out.push(Event::StartBold);
                rtf_inline_events(children, out);
                out.push(Event::EndBold);
            }
            Inline::Italic { children, .. } => {
                out.push(Event::StartItalic);
                rtf_inline_events(children, out);
                out.push(Event::EndItalic);
            }
            Inline::Underline { kind, children, .. } => {
                out.push(Event::StartUnderline { kind: *kind });
                rtf_inline_events(children, out);
                out.push(Event::EndUnderline);
            }
            Inline::Strikethrough {
                double, children, ..
            } => {
                out.push(Event::StartStrikethrough { double: *double });
                rtf_inline_events(children, out);
                out.push(Event::EndStrikethrough);
            }
            Inline::Link {
                url,
                field,
                children,
                ..
            } => {
                out.push(Event::StartLink {
                    url: url.clone(),
                    field: field.clone(),
                });
                rtf_inline_events(children, out);
                out.push(Event::EndLink);
            }
            Inline::Field {
                field, children, ..
            } => {
                out.push(Event::StartField {
                    field: field.clone(),
                });
                rtf_inline_events(children, out);
                out.push(Event::EndField);
            }
            Inline::Superscript { children, .. } => {
                out.push(Event::StartSuperscript);
                rtf_inline_events(children, out);
                out.push(Event::EndSuperscript);
            }
            Inline::Subscript { children, .. } => {
                out.push(Event::StartSubscript);
                rtf_inline_events(children, out);
                out.push(Event::EndSubscript);
            }
            Inline::FontSize { size, children, .. } => {
                out.push(Event::StartFontSize { size: *size });
                rtf_inline_events(children, out);
                out.push(Event::EndFontSize);
            }
            Inline::Color {
                r, g, b, children, ..
            } => {
                out.push(Event::StartColor {
                    r: *r,
                    g: *g,
                    b: *b,
                });
                rtf_inline_events(children, out);
                out.push(Event::EndColor);
            }
            Inline::AllCaps { children, .. } => {
                out.push(Event::StartAllCaps);
                rtf_inline_events(children, out);
                out.push(Event::EndAllCaps);
            }
            Inline::SmallCaps { children, .. } => {
                out.push(Event::StartSmallCaps);
                rtf_inline_events(children, out);
                out.push(Event::EndSmallCaps);
            }
            Inline::Hidden { children, .. } => {
                out.push(Event::StartHidden);
                rtf_inline_events(children, out);
                out.push(Event::EndHidden);
            }
            Inline::CharSpan {
                char_props,
                children,
                ..
            } => {
                out.push(Event::StartCharSpan {
                    char_props: char_props.clone(),
                });
                rtf_inline_events(children, out);
                out.push(Event::EndCharSpan);
            }
            Inline::Font { name, children, .. } => {
                out.push(Event::StartFont { name: name.clone() });
                rtf_inline_events(children, out);
                out.push(Event::EndFont);
            }
            Inline::BgColor {
                r, g, b, children, ..
            } => {
                out.push(Event::StartBgColor {
                    r: *r,
                    g: *g,
                    b: *b,
                });
                rtf_inline_events(children, out);
                out.push(Event::EndBgColor);
            }
            Inline::Lang { lcid, children, .. } => {
                out.push(Event::StartLang { lcid: *lcid });
                rtf_inline_events(children, out);
                out.push(Event::EndLang);
            }
            Inline::Footnote {
                endnote, content, ..
            } => {
                out.push(Event::StartFootnote { endnote: *endnote });
                for c in content {
                    rtf_block_events(c, out);
                }
                out.push(Event::EndFootnote);
            }
            Inline::Shape {
                x,
                y,
                width,
                height,
                z_order,
                shape_props,
                named_props,
                text,
                fallback_raw,
                ..
            } => {
                out.push(Event::StartShape {
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                    z_order: *z_order,
                    shape_props: shape_props.clone(),
                    named_props: named_props.clone(),
                    fallback_raw: fallback_raw.clone(),
                });
                for c in text {
                    rtf_block_events(c, out);
                }
                out.push(Event::EndShape);
            }
        }
    }
}

#[test]
fn rtf_events_equals_ast_projection_over_all_fixtures() {
    let root = fixtures_root().join("rtf");
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("fixtures/rtf dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = rtf_fmt::RtfDoc::parse(&input);
        let expected = rtf_ast_to_events(&doc);
        let actual: Vec<_> = rtf_fmt::RtfDoc::events(&input).collect();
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
        "expected to check a substantial number of rtf fixtures, got {checked}"
    );
}

#[test]
fn rtf_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("rtf");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/rtf dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let bulk: Vec<_> = rtf_fmt::RtfDoc::events(&input).collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                rtf_fmt::batch::StreamingParser::new(|e: rtf_fmt::OwnedEvent| streamed.push(e));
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
        "expected to check a substantial number of rtf fixtures, got {checked}"
    );

    if result.is_ok() {
        let probe_input = br"{\rtf1\ansi\deff0 Hello world\par";
        let mut delivered: Vec<rtf_fmt::OwnedEvent> = Vec::new();
        let mut parser = rtf_fmt::batch::StreamingParser::new(|e| delivered.push(e));
        parser.feed(probe_input);
        result = assert_streaming_parser_is_incremental("rtf", !delivered.is_empty());
    }
    assert_or_known_failure("rtf", "streaming_parser", result);
}

#[test]
fn rtf_streaming_writer_matches_builder_over_all_fixtures() {
    let root = fixtures_root().join("rtf");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/rtf dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read(&input_path).expect("read fixture input");
        let (doc, _diags) = rtf_fmt::RtfDoc::parse(&input);
        let built = String::from_utf8(doc.emit()).expect("emit output is UTF-8");

        let mut w = rtf_fmt::sem_writer::Writer::new(Vec::<u8>::new());
        for e in rtf_fmt::RtfDoc::events(&input) {
            w.write_event(e);
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():  \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
        checked += 1;
    }
    assert!(
        checked > 10,
        "expected to check a substantial number of rtf fixtures, got {checked}"
    );

    // The header has to be in the sink before finish().
    if result.is_ok() {
        use rtf_fmt::OwnedEvent as Event;
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = rtf_fmt::sem_writer::Writer::new(ObservableSink(observed.clone()));
        w.write_event(Event::StartDocument {
            fonts: vec![],
            colors: vec![],
            prolog: "\\ansi".to_string(),
        });
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote zero bytes to the sink after StartDocument and before finish() \
                 — expected genuine incremental writes"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("rtf", "streaming_writer", result);
}
