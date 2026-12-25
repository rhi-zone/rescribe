//! `events()`, `StreamingParser` and the streaming writer of markua against
//! its tree.

use crate::common::{find_input, fixtures_root};
use rescribe_fixtures::streaming_harness::{
    ObservableSink, adversarial_chunkings, assert_or_known_failure,
};
use rescribe_format_api::Emit;

mod markua_events_check {
    use super::{find_input, fixtures_root};
    use markua::ast::ListItem;
    use markua::{Block, Inline, MarkuaDoc, OwnedMarkuaEvent as E};

    /// The events `events()` must produce for `doc`.
    fn markua_ast_to_events(doc: &MarkuaDoc) -> Vec<E> {
        let mut out = Vec::new();
        block_events(&doc.blocks, &mut out);
        out
    }

    fn block_events(blocks: &[Block], out: &mut Vec<E>) {
        for block in blocks {
            block_event(block, out);
        }
    }

    fn item_events(item: &ListItem, out: &mut Vec<E>) {
        if item.preceded_by_blank {
            out.push(E::BlankLine);
        }
        out.push(E::StartListItem {
            number: item.number,
        });
        for (i, child) in item.children.iter().enumerate() {
            if item.gaps.contains(&i) {
                out.push(E::BlankLine);
            }
            block_event(child, out);
        }
        out.push(E::EndListItem);
    }

    fn block_event(block: &Block, out: &mut Vec<E>) {
        match block.clone() {
            Block::Paragraph { inlines, .. } => {
                out.push(E::StartParagraph);
                inline_events(&inlines, out);
                out.push(E::EndParagraph);
            }
            Block::Heading {
                level,
                setext,
                inlines,
                ..
            } => {
                out.push(E::StartHeading { level, setext });
                inline_events(&inlines, out);
                out.push(E::EndHeading);
            }
            Block::CodeBlock {
                content,
                language,
                meta,
                fence,
                ..
            } => out.push(E::CodeBlock {
                language,
                meta,
                fence,
                content: content.into(),
            }),
            Block::HtmlBlock { content, .. } => out.push(E::HtmlBlock(content.into())),
            Block::Blockquote {
                form,
                attributes,
                children,
                ..
            } => {
                out.push(E::StartBlockquote { form, attributes });
                block_events(&children, out);
                out.push(E::EndBlockquote);
            }
            Block::SpecialBlock {
                block_type,
                form,
                attributes,
                children,
                ..
            } => {
                out.push(E::StartSpecialBlock {
                    kind: block_type,
                    form,
                    attributes,
                });
                block_events(&children, out);
                out.push(E::EndSpecialBlock);
            }
            Block::List {
                ordered,
                marker,
                items,
                ..
            } => {
                out.push(E::StartList { ordered, marker });
                for item in &items {
                    item_events(item, out);
                }
                out.push(E::EndList);
            }
            Block::DefinitionList { items, .. } => {
                out.push(E::StartDefinitionList);
                for item in &items {
                    out.push(E::StartDefinitionTerm);
                    inline_events(&item.term, out);
                    out.push(E::EndDefinitionTerm);
                    for definition in &item.definitions {
                        out.push(E::StartDefinitionDesc);
                        block_events(&definition.children, out);
                        out.push(E::EndDefinitionDesc);
                    }
                }
                out.push(E::EndDefinitionList);
            }
            Block::FootnoteDefinition {
                label,
                endnote,
                children,
                ..
            } => {
                out.push(E::StartFootnoteDefinition { label, endnote });
                block_events(&children, out);
                out.push(E::EndFootnoteDefinition);
            }
            Block::LinkDefinition {
                label, url, title, ..
            } => out.push(E::LinkDefinition { label, url, title }),
            Block::Table {
                alignments, rows, ..
            } => {
                out.push(E::StartTable { alignments });
                for (i, row) in rows.iter().enumerate() {
                    out.push(E::StartTableRow { header: i == 0 });
                    for cell in &row.cells {
                        out.push(E::StartTableCell);
                        inline_events(&cell.inlines, out);
                        out.push(E::EndTableCell);
                    }
                    out.push(E::EndTableRow);
                }
                out.push(E::EndTable);
            }
            Block::HorizontalRule { marker, .. } => out.push(E::HorizontalRule { marker }),
            Block::PageBreak { .. } => out.push(E::PageBreak),
            Block::Directive {
                keyword, argument, ..
            } => out.push(E::Directive { keyword, argument }),
            Block::AttributeList {
                attributes,
                attached,
                ..
            } => out.push(E::BlockAttributes {
                attributes,
                attached,
            }),
            Block::Settings { content, .. } => out.push(E::Settings { content }),
            Block::MalformedBraces { content, .. } => out.push(E::MalformedBraces { content }),
            Block::QuizItem { kind, inlines, .. } => {
                out.push(E::StartQuizItem { kind });
                inline_events(&inlines, out);
                out.push(E::EndQuizItem);
            }
            Block::QuizHint { children, .. } => {
                out.push(E::StartQuizHint);
                block_events(&children, out);
                out.push(E::EndQuizHint);
            }
            Block::WrittenAnswer { children, .. } => {
                out.push(E::StartWrittenAnswer);
                block_events(&children, out);
                out.push(E::EndWrittenAnswer);
            }
            Block::QuizAnswer {
                points, content, ..
            } => out.push(E::QuizAnswer { points, content }),
        }
    }

    fn inline_events(inlines: &[Inline], out: &mut Vec<E>) {
        for inline in inlines {
            let (start, children, end) = match inline.clone() {
                Inline::Strong {
                    delimiter,
                    children,
                    ..
                } => (E::StartStrong { delimiter }, children, E::EndStrong),
                Inline::Emphasis {
                    delimiter,
                    children,
                    ..
                } => (E::StartEmphasis { delimiter }, children, E::EndEmphasis),
                Inline::Underline(c, _) => (E::StartUnderline, c, E::EndUnderline),
                Inline::Strikethrough(c, _) => (E::StartStrikethrough, c, E::EndStrikethrough),
                Inline::Subscript(c, _) => (E::StartSubscript, c, E::EndSubscript),
                Inline::Superscript(c, _) => (E::StartSuperscript, c, E::EndSuperscript),
                Inline::Span(c, _) => (E::StartSpan, c, E::EndSpan),
                Inline::Link {
                    url,
                    title,
                    children,
                    ..
                } => (E::StartLink { url, title }, children, E::EndLink),
                Inline::Image {
                    url, title, alt, ..
                } => (E::StartImage { url, title }, alt, E::EndImage),
                Inline::Reference {
                    label,
                    form,
                    image,
                    children,
                    ..
                } => (
                    E::StartReference { label, form, image },
                    children,
                    E::EndReference,
                ),
                other => {
                    out.push(leaf_event(other));
                    continue;
                }
            };
            out.push(start);
            inline_events(&children, out);
            out.push(end);
        }
    }

    fn leaf_event(inline: Inline) -> E {
        match inline {
            Inline::Text(text, _) => E::Text(text.into()),
            Inline::Code(code, _) => E::InlineCode(code.into()),
            Inline::Html(html, _) => E::InlineHtml(html.into()),
            Inline::Math {
                content, format, ..
            } => E::Math { content, format },
            Inline::Autolink { url, email, .. } => E::Autolink { url, email },
            Inline::FootnoteRef { label, endnote, .. } => E::FootnoteRef { label, endnote },
            Inline::AttributeList { attributes, .. } => E::InlineAttributes { attributes },
            Inline::Emoji(name, _) => E::Emoji { name },
            Inline::Blank { length, .. } => E::Blank { length },
            Inline::Substitution(substitution, _) => E::Substitution(substitution),
            Inline::LineBreak { backslash, .. } => E::LineBreak { backslash },
            Inline::SoftBreak(_) => E::SoftBreak,
            other => panic!("{other:?} has children"),
        }
    }

    #[test]
    fn markua_events_equals_ast_projection_over_all_fixtures() {
        let root = fixtures_root().join("markua");
        let mut checked = 0;
        let mut failures: Vec<String> = Vec::new();
        for entry in std::fs::read_dir(&root).expect("fixtures/markua dir") {
            let path = entry.unwrap().path();
            if !path.is_dir() {
                continue;
            }
            let Some(input_path) = find_input(&path) else {
                continue;
            };
            let input = std::fs::read_to_string(&input_path).expect("read fixture input");
            let (doc, _) = markua::parse_str(&input);
            let expected = markua_ast_to_events(&doc);
            let actual: Vec<E> = markua::events_str(&input).map(|e| e.into_owned()).collect();
            checked += 1;
            if expected != actual {
                let at = expected
                    .iter()
                    .zip(&actual)
                    .position(|(a, b)| a != b)
                    .unwrap_or(expected.len().min(actual.len()));
                failures.push(format!(
                    "{}: first divergence at event #{at} (expected len {}, actual len {})",
                    path.file_name().unwrap().to_string_lossy(),
                    expected.len(),
                    actual.len(),
                ));
            }
        }
        assert!(
            checked > 20,
            "expected to check a substantial number of markua fixtures, got {checked}"
        );
        assert!(
            failures.is_empty(),
            "events() diverged from the AST projection for {}/{checked} markua fixtures:\n\n{}",
            failures.len(),
            failures.join("\n\n")
        );
    }
}

/// `StreamingParser` fed a markua fixture under an adversarial chunking must
/// deliver the same event sequence `events()` delivers over the whole input.
#[test]
fn markua_streaming_parser_matches_events_under_adversarial_chunking() {
    let root = fixtures_root().join("markua");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/markua dir") {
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
        let bulk: Vec<markua::OwnedMarkuaEvent> = markua::events_str(input_str)
            .map(|e| e.into_owned())
            .collect();
        checked += 1;

        for (chunking_name, chunks) in adversarial_chunkings(&input) {
            let mut streamed = Vec::new();
            let mut parser =
                markua::batch::StreamingParser::new(|e: markua::OwnedMarkuaEvent| streamed.push(e));
            for chunk in chunks {
                parser.feed(&chunk);
            }
            parser.finish();
            if bulk != streamed && result.is_ok() {
                result = Err(format!(
                    "StreamingParser diverged from events() for fixture {name} under chunking \
                     {chunking_name}:\n  events():         {bulk:?}\n  StreamingParser: \
                     {streamed:?}"
                ));
            }
        }
    }
    assert!(
        checked > 20,
        "expected to check a substantial number of markua fixtures, got {checked}"
    );
    assert_or_known_failure("markua", "streaming_parser", result);
}

/// The streaming writer must write what `emit()` does, and write finished
/// blocks before `finish()`.
#[test]
fn markua_streaming_writer_byte_identical_to_builder_over_all_fixtures() {
    let root = fixtures_root().join("markua");
    let mut checked = 0;
    let mut result: Result<(), String> = Ok(());
    for entry in std::fs::read_dir(&root).expect("fixtures/markua dir") {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Some(input_path) = find_input(&path) else {
            continue;
        };
        let input = std::fs::read_to_string(&input_path).expect("read fixture input");
        let (doc, _) = markua::parse_str(&input);
        let built = String::from_utf8(doc.emit()).expect("emit output is UTF-8");

        let mut w = markua::Writer::new(Vec::<u8>::new());
        for e in markua::events_str(&input) {
            w.write_event(e.into_owned());
        }
        let streamed = String::from_utf8(w.finish()).expect("streaming writer output is UTF-8");
        checked += 1;

        if built != streamed && result.is_ok() {
            result = Err(format!(
                "streaming Writer diverged from emit() for fixture {name}:\n  emit():   \
                 {built:?}\n  streamed: {streamed:?}"
            ));
        }
    }
    assert!(
        checked > 20,
        "expected to check a substantial number of markua fixtures, got {checked}"
    );

    if result.is_ok() {
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
        let mut w = markua::Writer::new(ObservableSink(observed.clone()));
        w.write_event(markua::OwnedMarkuaEvent::StartHeading {
            level: 1,
            setext: false,
        });
        w.write_event(markua::OwnedMarkuaEvent::Text("Hello".into()));
        w.write_event(markua::OwnedMarkuaEvent::EndHeading);
        w.write_event(markua::OwnedMarkuaEvent::StartParagraph);
        w.write_event(markua::OwnedMarkuaEvent::Text("World".into()));
        w.write_event(markua::OwnedMarkuaEvent::EndParagraph);
        let pre_finish = observed.borrow().len();
        let _ = w.finish();
        if pre_finish == 0 {
            result = Err("Writer wrote nothing before finish()".to_string());
        }
    }
    assert_or_known_failure("markua", "streaming_writer", result);
}
