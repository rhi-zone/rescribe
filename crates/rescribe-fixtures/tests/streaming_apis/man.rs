//! Streaming-API cross-checks for man; `common.rs` has the shared helpers.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use man_fmt::{Block, Inline, ManDoc, ManEvent, OwnedManEvent, ParagraphForm};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use std::borrow::Cow;

/// Name and content of every man fixture.
fn inputs() -> Vec<(String, String)> {
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(fixtures_root().join("man")).expect("fixtures/man dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        if let Some(input) = find_input(&path) {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            inputs.push((
                name,
                std::fs::read_to_string(input).expect("read fixture input"),
            ));
        }
    }
    assert!(
        inputs.len() > 50,
        "expected a substantial number of man fixtures, got {}",
        inputs.len()
    );
    inputs
}

fn events_of(input: &str) -> Vec<OwnedManEvent> {
    man_fmt::man_events(input)
        .map(ManEvent::into_owned)
        .collect()
}

fn own(s: &str) -> Cow<'static, str> {
    Cow::Owned(s.to_string())
}

fn own_option(s: &Option<String>) -> Option<Cow<'static, str>> {
    s.as_deref().map(own)
}

fn ast_to_events(doc: &ManDoc) -> Vec<OwnedManEvent> {
    let mut out = vec![ManEvent::StartDocument];
    let (before, after) = doc.blocks.split_at(doc.header_index);
    block_events(before, &mut out);
    if doc.has_header() {
        out.push(ManEvent::Metadata {
            title: own_option(&doc.title),
            section: own_option(&doc.section),
            date: own_option(&doc.date),
            source: own_option(&doc.source),
            manual: own_option(&doc.manual),
            extra: doc.extra.iter().map(|s| own(s)).collect(),
        });
    }
    block_events(after, &mut out);
    out.push(ManEvent::EndDocument);
    out
}

fn block_events(blocks: &[Block], out: &mut Vec<OwnedManEvent>) {
    for block in blocks {
        match block {
            Block::Heading { level, inlines, .. } => {
                out.push(ManEvent::StartHeading { level: *level });
                inline_events(inlines, out);
                out.push(ManEvent::EndHeading);
            }
            Block::Paragraph {
                form,
                indent,
                inlines,
                ..
            } => {
                out.push(ManEvent::StartParagraph {
                    form: *form,
                    indent: own_option(indent),
                });
                inline_events(inlines, out);
                out.push(ManEvent::EndParagraph);
            }
            Block::IndentedParagraph {
                indent, inlines, ..
            } => {
                out.push(ManEvent::StartIndentedParagraph {
                    indent: own_option(indent),
                });
                inline_events(inlines, out);
                out.push(ManEvent::EndIndentedParagraph);
            }
            Block::CodeBlock { inlines, .. } => {
                out.push(ManEvent::StartCodeBlock);
                inline_events(inlines, out);
                out.push(ManEvent::EndCodeBlock);
            }
            Block::ExampleBlock { inlines, .. } => {
                out.push(ManEvent::StartExampleBlock);
                inline_events(inlines, out);
                out.push(ManEvent::EndExampleBlock);
            }
            Block::Synopsis { inlines, .. } => {
                out.push(ManEvent::StartSynopsis);
                inline_events(inlines, out);
                out.push(ManEvent::EndSynopsis);
            }
            Block::Inset { indent, blocks, .. } => {
                out.push(ManEvent::StartInset {
                    indent: own_option(indent),
                });
                block_events(blocks, out);
                out.push(ManEvent::EndInset);
            }
            Block::List { ordered, items, .. } => {
                out.push(ManEvent::StartList { ordered: *ordered });
                for item in items {
                    out.push(ManEvent::StartListItem {
                        marker: own(&item.marker),
                        indent: own_option(&item.indent),
                    });
                    block_events(&item.blocks, out);
                    out.push(ManEvent::EndListItem);
                }
                out.push(ManEvent::EndList);
            }
            Block::DefinitionList { items, .. } => {
                out.push(ManEvent::StartDefinitionList);
                for item in items {
                    out.push(ManEvent::StartDefinitionItem {
                        form: item.form,
                        indent: own_option(&item.indent),
                    });
                    for term in &item.terms {
                        out.push(ManEvent::StartDefinitionTerm);
                        inline_events(&term.inlines, out);
                        out.push(ManEvent::EndDefinitionTerm);
                    }
                    block_events(&item.blocks, out);
                    out.push(ManEvent::EndDefinitionItem);
                }
                out.push(ManEvent::EndDefinitionList);
            }
            Block::VerticalSpace { distance, .. } => out.push(ManEvent::VerticalSpace {
                distance: own_option(distance),
            }),
            Block::HorizontalRule { .. } => out.push(ManEvent::HorizontalRule),
            Block::Comment { text, hint, .. } => out.push(ManEvent::Comment {
                text: own(text),
                hint: *hint,
            }),
            Block::Raw { source, .. } => out.push(ManEvent::RawBlock {
                source: own(source),
            }),
        }
    }
}

fn inline_events(inlines: &[Inline], out: &mut Vec<OwnedManEvent>) {
    for inline in inlines {
        match inline {
            Inline::Text(text, _) => out.push(ManEvent::Text(own(text))),
            Inline::Code(text, _) => out.push(ManEvent::Code(own(text))),
            Inline::Escape { source, text, .. } => out.push(ManEvent::Escape {
                source: own(source),
                text: own(text),
            }),
            Inline::Bold(children, _) => {
                out.push(ManEvent::StartBold);
                inline_events(children, out);
                out.push(ManEvent::EndBold);
            }
            Inline::Italic(children, _) => {
                out.push(ManEvent::StartItalic);
                inline_events(children, out);
                out.push(ManEvent::EndItalic);
            }
            Inline::Superscript(children, _) => {
                out.push(ManEvent::StartSuperscript);
                inline_events(children, out);
                out.push(ManEvent::EndSuperscript);
            }
            Inline::Subscript(children, _) => {
                out.push(ManEvent::StartSubscript);
                inline_events(children, out);
                out.push(ManEvent::EndSubscript);
            }
            Inline::Link {
                form,
                url,
                children,
                trailing,
                ..
            } => {
                out.push(ManEvent::StartLink {
                    form: *form,
                    url: own(url),
                });
                inline_events(children, out);
                if !trailing.is_empty() {
                    out.push(ManEvent::StartTrailing);
                    inline_events(trailing, out);
                    out.push(ManEvent::EndTrailing);
                }
                out.push(ManEvent::EndLink);
            }
            Inline::Macro { name, args, .. } => {
                out.push(ManEvent::StartMacro { name: *name });
                for arg in args {
                    out.push(ManEvent::StartMacroArg);
                    inline_events(arg, out);
                    out.push(ManEvent::EndMacroArg);
                }
                out.push(ManEvent::EndMacro);
            }
            Inline::SoftBreak(_) => out.push(ManEvent::SoftBreak),
            Inline::LineBreak(_) => out.push(ManEvent::LineBreak),
            Inline::LineJoin(_) => out.push(ManEvent::LineJoin),
            Inline::Comment { text, own_line, .. } => out.push(ManEvent::InlineComment {
                text: own(text),
                own_line: *own_line,
            }),
            Inline::Raw { source, .. } => out.push(ManEvent::RawInline {
                source: own(source),
            }),
        }
    }
}

#[test]
fn man_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in inputs() {
        let (doc, _) = man_fmt::parse(&input);
        assert_eq!(
            ast_to_events(&doc),
            events_of(&input),
            "events() diverged from the AST projection for fixture {name}"
        );
    }
}

fn check_streaming_parser() -> Result<(), String> {
    for (name, input) in inputs() {
        let bulk = events_of(&input);
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = man_fmt::StreamingParser::new(|event| streamed.push(event));
            for chunk in &chunks {
                parser.feed(chunk);
            }
            parser.finish();
            if bulk != streamed {
                return Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking {chunking}"
                ));
            }
        }
    }

    let mut delivered: Vec<OwnedManEvent> = Vec::new();
    let mut parser = man_fmt::StreamingParser::new(|event| delivered.push(event));
    parser.feed(b".SH NAME\ntest\n\n.PP\nUnterminated paragraph text");
    drop(parser);
    // The start of the document doesn't depend on the input.
    assert_streaming_parser_is_incremental("man", delivered.contains(&ManEvent::EndParagraph))
}

#[test]
fn man_streaming_parser_matches_events_under_adversarial_chunking() {
    assert_or_known_failure("man", "streaming_parser", check_streaming_parser());
}

fn check_streaming_writer() -> Result<(), String> {
    for (name, input) in inputs() {
        let built = man_fmt::emit(&man_fmt::parse(&input).0);
        let mut writer = man_fmt::Writer::new(Vec::new());
        man_fmt::man_events(&input).for_each(|event| writer.write_event(event));
        let streamed = writer.finish();
        if built != streamed {
            return Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():   {:?}\n  streamed: {:?}",
                String::from_utf8_lossy(&built),
                String::from_utf8_lossy(&streamed),
            ));
        }
    }

    let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut writer = man_fmt::Writer::new(ObservableSink(observed.clone()));
    writer.write_event(ManEvent::StartParagraph {
        form: ParagraphForm::Pp,
        indent: None,
    });
    writer.write_event(ManEvent::Text("Hello world".into()));
    writer.write_event(ManEvent::EndParagraph);
    if observed.borrow().is_empty() {
        return Err("Writer wrote nothing before finish() after a whole paragraph".to_string());
    }
    Ok(())
}

#[test]
fn man_streaming_writer_matches_builder_over_all_fixtures() {
    assert_or_known_failure("man", "streaming_writer", check_streaming_writer());
}
