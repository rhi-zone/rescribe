//! Streaming-API cross-checks for rst.

use crate::common::{assert_streaming_parser_is_incremental, find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rst_fmt::{Block, DirectiveHead, EventKind, Inline, OwnedEvent, RstDoc, Span, Tag, TagEnd};
use std::cell::RefCell;
use std::rc::Rc;

/// What `events()` must report for a tree. The span is that of an element's end
/// or of a leaf; `None` where the tree does not record it.
type Expected<'a> = Vec<(EventKind<'a>, Option<Span>)>;

fn element<'a>(
    out: &mut Expected<'a>,
    tag: Tag<'a>,
    span: Option<Span>,
    content: impl FnOnce(&mut Expected<'a>),
) {
    let end: TagEnd = tag.end();
    out.push((EventKind::Start(tag), None));
    content(out);
    out.push((EventKind::End(end), span));
}

fn head(h: &DirectiveHead<'_>) -> DirectiveHead<'static> {
    h.clone().into_owned()
}

fn project_blocks<'a>(blocks: &'a [Block<'_>], out: &mut Expected<'a>) {
    for b in blocks {
        project_block(b, out);
    }
}

fn project_block<'a>(b: &'a Block<'_>, out: &mut Expected<'a>) {
    let span = Some(b.span());
    match b {
        Block::Paragraph { inlines, .. } => {
            element(out, Tag::Paragraph, span, |o| project_inlines(inlines, o));
        }
        Block::Heading {
            level,
            adornment,
            inlines,
            ..
        } => {
            let tag = Tag::Heading {
                level: *level,
                adornment: *adornment,
            };
            element(out, tag, span, |o| project_inlines(inlines, o));
        }
        Block::Attribution { inlines, .. } => {
            element(out, Tag::Attribution, span, |o| project_inlines(inlines, o));
        }
        Block::ParsedLiteral {
            head: h, inlines, ..
        } => {
            let tag = Tag::ParsedLiteral { head: head(h) };
            element(out, tag, span, |o| project_inlines(inlines, o));
        }
        Block::Blockquote { children, .. } => {
            element(out, Tag::Blockquote, span, |o| project_blocks(children, o));
        }
        Block::FootnoteDef {
            label, children, ..
        } => {
            let label = label.as_ref().into();
            element(out, Tag::FootnoteDef { label }, span, |o| {
                project_blocks(children, o);
            });
        }
        Block::CitationDef {
            label, children, ..
        } => {
            let label = label.as_ref().into();
            element(out, Tag::CitationDef { label }, span, |o| {
                project_blocks(children, o);
            });
        }
        Block::SubstitutionDef { name, children, .. } => {
            let name = name.as_ref().into();
            element(out, Tag::SubstitutionDef { name }, span, |o| {
                project_blocks(children, o);
            });
        }
        Block::Directive {
            head: h,
            title,
            children,
            ..
        } => element(out, Tag::Directive { head: head(h) }, span, |o| {
            if !title.is_empty() {
                element(o, Tag::DirectiveTitle, None, |o| project_inlines(title, o));
            }
            project_blocks(children, o);
        }),
        Block::List { marker, items, .. } => {
            element(out, Tag::List { marker: *marker }, span, |o| {
                for i in items {
                    element(o, Tag::ListItem, Some(i.span), |o| {
                        project_blocks(&i.children, o);
                    });
                }
            });
        }
        Block::DefinitionList { items, .. } => {
            element(out, Tag::DefinitionList, span, |o| {
                for i in items {
                    element(o, Tag::DefinitionItem, Some(i.span), |o| {
                        element(o, Tag::DefinitionTerm, None, |o| {
                            project_inlines(&i.term, o);
                        });
                        for c in &i.classifiers {
                            element(o, Tag::Classifier, None, |o| project_inlines(c, o));
                        }
                        project_blocks(&i.children, o);
                    });
                }
            });
        }
        Block::FieldList { fields, .. } => element(out, Tag::FieldList, span, |o| {
            for f in fields {
                element(o, Tag::Field, Some(f.span), |o| {
                    element(o, Tag::FieldName, None, |o| project_inlines(&f.name, o));
                    project_blocks(&f.children, o);
                });
            }
        }),
        Block::OptionList { items, .. } => element(out, Tag::OptionList, span, |o| {
            for i in items {
                let options = i.options.iter().map(|s| s.as_ref().into()).collect();
                element(o, Tag::OptionItem { options }, Some(i.span), |o| {
                    project_blocks(&i.children, o);
                });
            }
        }),
        Block::LineBlock { lines, .. } => element(out, Tag::LineBlock, span, |o| {
            for l in lines {
                element(o, Tag::Line { indent: l.indent }, Some(l.span), |o| {
                    project_inlines(&l.inlines, o);
                });
            }
        }),
        Block::Table { rows, .. } => element(out, Tag::Table, span, |o| {
            for r in rows {
                let is_header = r.is_header;
                element(o, Tag::TableRow { is_header }, Some(r.span), |o| {
                    for c in &r.cells {
                        let tag = Tag::TableCell {
                            colspan: c.colspan,
                            rowspan: c.rowspan,
                        };
                        element(o, tag, Some(c.span), |o| project_blocks(&c.children, o));
                    }
                });
            }
        }),
        Block::HorizontalRule { marker, .. } => {
            out.push((EventKind::HorizontalRule { marker: *marker }, span));
        }
        Block::LiteralBlock { kind, content, .. } => {
            let content = content.as_ref().into();
            let kind = *kind;
            out.push((EventKind::LiteralBlock { kind, content }, span));
        }
        Block::LiteralDirective {
            head: h, content, ..
        } => {
            let event = EventKind::LiteralDirective {
                head: head(h),
                content: content.as_ref().into(),
            };
            out.push((event, span));
        }
        Block::Target(t) => {
            let event = EventKind::Target {
                name: t.name.as_ref().into(),
                url: t.url.as_ref().into(),
                indirect: t.indirect,
            };
            out.push((event, span));
        }
        Block::Comment { content, .. } => {
            out.push((EventKind::Comment(content.as_ref().into()), span));
        }
    }
}

fn project_inlines<'a>(inlines: &'a [Inline<'_>], out: &mut Expected<'a>) {
    for i in inlines {
        let span = Some(i.span());
        let leaf = match i {
            Inline::Emphasis(c, _) => {
                element(out, Tag::Emphasis, span, |o| project_inlines(c, o));
                continue;
            }
            Inline::Strong(c, _) => {
                element(out, Tag::Strong, span, |o| project_inlines(c, o));
                continue;
            }
            Inline::Role { role, children, .. } => {
                let role = role.as_ref().into();
                element(out, Tag::Role { role }, span, |o| {
                    project_inlines(children, o);
                });
                continue;
            }
            Inline::Link {
                url,
                kind,
                children,
                ..
            } => {
                let url = url.as_ref().into();
                element(out, Tag::Link { url, kind: *kind }, span, |o| {
                    project_inlines(children, o);
                });
                continue;
            }
            Inline::Reference {
                name,
                kind,
                children,
                ..
            } => {
                let name = name.as_ref().into();
                element(out, Tag::Reference { name, kind: *kind }, span, |o| {
                    project_inlines(children, o);
                });
                continue;
            }
            Inline::Text(s, _) => EventKind::Text(s.as_ref().into()),
            Inline::SoftBreak(_) => EventKind::SoftBreak,
            Inline::Code(s, _) => EventKind::Code(s.as_ref().into()),
            Inline::RawRole { role, content, .. } => EventKind::RawRole {
                role: role.as_ref().into(),
                content: content.as_ref().into(),
            },
            Inline::FootnoteRef { label, .. } => EventKind::FootnoteRef {
                label: label.as_ref().into(),
            },
            Inline::CitationRef { label, .. } => EventKind::CitationRef {
                label: label.as_ref().into(),
            },
            Inline::SubstitutionRef {
                name, reference, ..
            } => EventKind::SubstitutionRef {
                name: name.as_ref().into(),
                reference: *reference,
            },
            Inline::InlineTarget(name, _) => EventKind::InlineTarget(name.as_ref().into()),
        };
        out.push((leaf, span));
    }
}

/// Names and contents of the rst fixtures.
fn fixtures() -> Vec<(String, String)> {
    let root = fixtures_root().join("rst");
    let fixtures: Vec<_> = std::fs::read_dir(&root)
        .expect("fixtures/rst dir")
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let input = std::fs::read_to_string(find_input(&path)?).expect("read fixture input");
            Some((path.file_name()?.to_string_lossy().into_owned(), input))
        })
        .collect();
    assert!(fixtures.len() > 50, "found {} fixtures", fixtures.len());
    fixtures
}

fn parse(input: &str) -> RstDoc<'_> {
    let Ok(doc) = rst_fmt::parse(input);
    doc
}

#[test]
fn rst_events_equals_ast_projection_over_all_fixtures() {
    for (name, input) in fixtures() {
        let doc = parse(&input);
        let mut expected = Vec::new();
        project_blocks(&doc.blocks, &mut expected);
        let actual: Vec<_> = rst_fmt::events(&input).collect();
        for ((kind, span), event) in expected.iter().zip(&actual) {
            assert_eq!(*kind, event.kind, "fixture {name}");
            assert!(
                span.is_none_or(|s| s == event.span),
                "fixture {name}: {event:?} should be at {span:?}"
            );
        }
        assert_eq!(expected.len(), actual.len(), "fixture {name}");
    }
}

#[test]
fn rst_streaming_parser_matches_events_under_adversarial_chunking() {
    let mut result = Ok(());
    for (name, input) in fixtures() {
        let whole: Vec<_> = rst_fmt::events(&input).map(|e| e.into_owned()).collect();
        for (chunking, chunks) in adversarial_chunkings(input.as_bytes()) {
            let mut streamed = Vec::new();
            let mut parser = rst_fmt::StreamingParser::new(|e: OwnedEvent| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if whole != streamed && result.is_ok() {
                result = Err(format!(
                    "fixture {name}, chunking {chunking}:\n  events():        {whole:?}\n  \
                     StreamingParser: {streamed:?}"
                ));
            }
        }
    }
    assert_or_known_failure("rst", "streaming_parser", result);
}

#[test]
fn rst_streaming_parser_delivers_events_before_finish() {
    let delivered = Rc::new(RefCell::new(0));
    let count = delivered.clone();
    let mut parser = rst_fmt::StreamingParser::new(move |_: OwnedEvent| *count.borrow_mut() += 1);
    parser.feed(b"Title\n=====\n\nA paragraph.\n\nAn unfinished *para");
    let before = *delivered.borrow();
    if let Err(e) = assert_streaming_parser_is_incremental("rst", before > 0) {
        panic!("{e}");
    }
    parser.finish();
    assert!(*delivered.borrow() > before);
}

#[test]
fn rst_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    for (name, input) in fixtures() {
        let built = rst_fmt::emit(&parse(&input));
        let mut writer = rst_fmt::Writer::new(Vec::new());
        for event in rst_fmt::events(&input) {
            writer.write_event(event);
        }
        assert_eq!(
            String::from_utf8_lossy(&built),
            String::from_utf8_lossy(&writer.finish()),
            "fixture {name}"
        );
    }
}

#[test]
fn rst_streaming_writer_writes_before_finish() {
    let written = Rc::new(RefCell::new(Vec::new()));
    let mut writer = rst_fmt::Writer::new(ObservableSink(written.clone()));
    let input = "Title\n=====\n\nA paragraph.\n\n- item\n\nLast.\n";
    for event in rst_fmt::events(input) {
        writer.write_event(event);
    }
    let before = written.borrow().len();
    assert!(before > 0, "nothing was written before finish()");
    writer.finish();
    assert_eq!(*written.borrow(), rst_fmt::emit(&parse(input)));
}
