//! Streaming-API cross-checks for mediawiki.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};

/// `events()` against a projection of the tree `parse()` returns.
mod mediawiki_events_check {
    use super::{assert_or_known_failure, find_input, fixtures_root};
    use mediawiki_fmt::ast::{Block, DefinitionKind, Inline, MediawikiDoc, TableCaption};
    use mediawiki_fmt::events::OwnedEvent;
    type Event = OwnedEvent;

    fn mw_ast_to_events(doc: &MediawikiDoc) -> Vec<Event> {
        let mut out = Vec::new();
        mw_blocks(&doc.blocks, &mut out);
        out
    }

    fn mw_blocks(blocks: &[Block], out: &mut Vec<Event>) {
        blocks.iter().for_each(|b| mw_block_events(b, out));
    }

    fn mw_nest(start: Event, children: &[Inline], end: Event, out: &mut Vec<Event>) {
        out.push(start);
        children.iter().for_each(|i| mw_inline_event(i, out));
        out.push(end);
    }

    fn mw_captions(captions: &[TableCaption], row: usize, out: &mut Vec<Event>) {
        for c in captions.iter().filter(|c| c.row == row) {
            let start = Event::StartTableCaption {
                attrs: c.attrs.clone().into(),
            };
            mw_nest(start, &c.inlines, Event::EndTableCaption, out);
        }
    }

    fn mw_block_events(b: &Block, out: &mut Vec<Event>) {
        match b.clone() {
            Block::Paragraph { inlines, .. } => {
                mw_nest(Event::StartParagraph, &inlines, Event::EndParagraph, out);
            }
            Block::Heading { level, inlines, .. } => {
                let start = Event::StartHeading { level };
                mw_nest(start, &inlines, Event::EndHeading, out);
            }
            Block::Preformatted { inlines, .. } => {
                mw_nest(
                    Event::StartPreformatted,
                    &inlines,
                    Event::EndPreformatted,
                    out,
                );
            }
            Block::CodeBlock {
                tag,
                language,
                attrs,
                content,
                ..
            } => out.push(Event::CodeBlock {
                tag: tag.into(),
                language: language.map(Into::into),
                attrs: attrs.into(),
                content: content.into(),
            }),
            Block::PreBlock { attrs, content, .. } => out.push(Event::PreBlock {
                attrs: attrs.into(),
                content: content.into(),
            }),
            Block::List { ordered, items, .. } => {
                out.push(Event::StartList { ordered });
                for item in &items {
                    out.push(Event::StartListItem);
                    mw_blocks(&item.blocks, out);
                    out.push(Event::EndListItem);
                }
                out.push(Event::EndList);
            }
            Block::DefinitionList { items, .. } => {
                out.push(Event::StartDefinitionList);
                for item in &items {
                    match item.kind {
                        DefinitionKind::Term => {
                            out.push(Event::StartDefinitionTerm);
                            mw_blocks(&item.blocks, out);
                            out.push(Event::EndDefinitionTerm);
                        }
                        DefinitionKind::Description { same_line } => {
                            out.push(Event::StartDefinitionDesc { same_line });
                            mw_blocks(&item.blocks, out);
                            out.push(Event::EndDefinitionDesc);
                        }
                    }
                }
                out.push(Event::EndDefinitionList);
            }
            Block::HorizontalRule { tag, .. } => out.push(Event::HorizontalRule { tag }),
            Block::Table {
                attrs,
                captions,
                rows,
                ..
            } => {
                out.push(Event::StartTable {
                    attrs: attrs.into(),
                });
                for (i, row) in rows.iter().enumerate() {
                    mw_captions(&captions, i, out);
                    out.push(Event::StartTableRow {
                        marker: row.marker,
                        attrs: row.attrs.clone().into(),
                    });
                    for cell in &row.cells {
                        out.push(Event::StartTableCell {
                            is_header: cell.is_header,
                            same_line: cell.same_line,
                            attrs: cell.attrs.clone().into(),
                        });
                        mw_blocks(&cell.blocks, out);
                        out.push(Event::EndTableCell);
                    }
                    out.push(Event::EndTableRow);
                }
                mw_captions(&captions, rows.len(), out);
                out.push(Event::EndTable);
            }
            Block::Blockquote {
                attrs, children, ..
            } => {
                out.push(Event::StartBlockquote {
                    attrs: attrs.into(),
                });
                mw_blocks(&children, out);
                out.push(Event::EndBlockquote);
            }
            Block::HtmlBlock { tag, children, .. } => {
                out.push(Event::StartHtmlBlock { tag });
                mw_blocks(&children, out);
                out.push(Event::EndHtmlBlock);
            }
            Block::Comment { content, .. } => out.push(Event::BlockComment {
                content: content.into(),
            }),
            Block::Redirect { target, .. } => out.push(Event::Redirect {
                target: target.into(),
            }),
            Block::RawBlock { content, .. } => out.push(Event::RawBlock {
                content: content.into(),
            }),
        }
    }

    fn mw_inline_event(i: &Inline, out: &mut Vec<Event>) {
        match i.clone() {
            Inline::Text { text, .. } => out.push(Event::Text(text.into())),
            Inline::Bold { tag, children, .. } => {
                mw_nest(Event::StartBold { tag }, &children, Event::EndBold, out);
            }
            Inline::Italic { tag, children, .. } => {
                mw_nest(Event::StartItalic { tag }, &children, Event::EndItalic, out);
            }
            Inline::Strikeout { tag, children, .. } => {
                let start = Event::StartStrikethrough { tag };
                mw_nest(start, &children, Event::EndStrikethrough, out);
            }
            Inline::Underline {
                attrs, children, ..
            } => {
                let attrs = attrs.into();
                let start = Event::StartUnderline { attrs };
                mw_nest(start, &children, Event::EndUnderline, out);
            }
            Inline::Subscript {
                attrs, children, ..
            } => {
                let attrs = attrs.into();
                let start = Event::StartSubscript { attrs };
                mw_nest(start, &children, Event::EndSubscript, out);
            }
            Inline::Superscript {
                attrs, children, ..
            } => {
                let attrs = attrs.into();
                let start = Event::StartSuperscript { attrs };
                mw_nest(start, &children, Event::EndSuperscript, out);
            }
            Inline::Code { tag, children, .. } => {
                mw_nest(Event::StartCode { tag }, &children, Event::EndCode, out);
            }
            Inline::Html { tag, children, .. } => {
                mw_nest(Event::StartHtml { tag }, &children, Event::EndHtml, out);
            }
            Inline::Link {
                kind,
                target,
                children,
                trail,
                ..
            } => {
                let target = target.into();
                let trail = trail.into();
                let start = Event::StartLink { kind, target };
                mw_nest(start, &children, Event::EndLink { trail }, out);
            }
            Inline::Image {
                namespace,
                target,
                options,
                caption,
                ..
            } => {
                let start = Event::StartImage {
                    namespace: namespace.into(),
                    target: target.into(),
                    options: options.into_iter().map(Into::into).collect(),
                };
                mw_nest(start, &caption, Event::EndImage, out);
            }
            Inline::LineBreak { attrs, .. } => out.push(Event::LineBreak {
                attrs: attrs.into(),
            }),
            Inline::SoftBreak { .. } => out.push(Event::SoftBreak),
            Inline::FootnoteRef {
                label,
                attrs,
                content,
                ..
            } => {
                let (label, attrs) = (label.into(), attrs.into());
                match content {
                    Some(content) => {
                        let start = Event::StartFootnote { label, attrs };
                        mw_nest(start, &content, Event::EndFootnote, out);
                    }
                    None => out.push(Event::FootnoteRef { label, attrs }),
                }
            }
            Inline::MathInline { attrs, source, .. } => out.push(Event::MathInline {
                attrs: attrs.into(),
                source: source.into(),
            }),
            Inline::Template { content, .. } => out.push(Event::Template {
                content: content.into(),
            }),
            Inline::Nowiki { content, .. } => out.push(Event::Nowiki {
                content: content.into(),
            }),
            Inline::MagicWord { word, .. } => out.push(Event::MagicWord { word: word.into() }),
            Inline::Comment { content, .. } => out.push(Event::InlineComment {
                content: content.into(),
            }),
            Inline::Extension { tag, content, .. } => out.push(Event::Extension {
                tag,
                content: content.map(Into::into),
            }),
            Inline::RawInline { content, .. } => out.push(Event::RawInline {
                content: content.into(),
            }),
        }
    }

    #[test]
    fn mediawiki_events_equals_ast_projection_over_all_fixtures() {
        let root = fixtures_root().join("mediawiki");
        let mut checked = 0;
        let mut result: Result<(), String> = Ok(());
        for entry in std::fs::read_dir(&root).expect("fixtures/mediawiki dir") {
            let path = entry.unwrap().path();
            if !path.is_dir() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let Some(input_path) = find_input(&path) else {
                continue;
            };
            let input = std::fs::read_to_string(&input_path).expect("read fixture input");
            let (doc, _diags) = mediawiki_fmt::parse::parse_str(&input);
            let expected = mw_ast_to_events(&doc);
            let actual: Vec<OwnedEvent> = mediawiki_fmt::events(&input)
                .map(|e| e.into_owned())
                .collect();
            checked += 1;
            if expected != actual && result.is_ok() {
                result = Err(format!(
                    "events() diverged from the AST projection for fixture {name}:\n  \
                     ast-derived: {expected:?}\n  events():    {actual:?}"
                ));
            }
        }
        assert!(
            checked > 20,
            "expected to check a substantial number of mediawiki fixtures, got {checked}"
        );
        assert_or_known_failure("mediawiki", "events", result);
    }
}

/// `StreamingParser` fed a mediawiki fixture under an adversarial chunking
/// must deliver the same event sequence `events()` delivers over the whole
/// input.
#[test]
fn mediawiki_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("mediawiki");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/mediawiki dir") {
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
        let bulk: Vec<mediawiki_fmt::OwnedEvent> = mediawiki_fmt::events(input_str)
            .map(|e| e.into_owned())
            .collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser = mediawiki_fmt::StreamingParser::new(|e: mediawiki_fmt::OwnedEvent| {
                streamed.push(e)
            });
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
    assert!(
        checked > 20,
        "expected to check a substantial number of mediawiki fixtures, got {checked}"
    );
    assert_or_known_failure("mediawiki", "streaming_parser", result);
}

/// The streaming `Writer` driven with `events(input)` must reproduce what
/// `emit()` produces for the AST `parse(input)` returned, and must reach the
/// sink before `finish()`.
#[test]
fn mediawiki_streaming_writer_matches_builder_over_all_fixtures() {
    let root = fixtures_root().join("mediawiki");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/mediawiki dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _) = mediawiki_fmt::parse_str(&input);
        let built =
            String::from_utf8(mediawiki_fmt::Emit::emit(&doc)).expect("emit() output is UTF-8");

        let mut w = mediawiki_fmt::Writer::new(Vec::<u8>::new());
        for e in mediawiki_fmt::events(&input) {
            w.write_event(e.into_owned());
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");

        checked += 1;
        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {}:\n  emit():  {built:?}\n  \
                 Writer(): {streamed:?}",
                path.display()
            ));
        }
    }
    assert!(
        checked > 20,
        "expected to check a substantial number of mediawiki fixtures, got {checked}"
    );

    if result.is_ok() {
        use mediawiki_fmt::OwnedEvent;
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = mediawiki_fmt::Writer::new(ObservableSink(observed.clone()));
        w.write_event(OwnedEvent::StartParagraph);
        w.write_event(OwnedEvent::Text("Hello world".to_string().into()));
        w.write_event(OwnedEvent::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err(
                "Writer wrote nothing to the sink for a complete paragraph before finish()"
                    .to_string(),
            );
        }
    }
    assert_or_known_failure("mediawiki", "streaming_writer", result);
}
