#![no_main]
//! Texinfo roundtrip fuzz target.
//!
//! Generates arbitrary TexinfoDocs (paragraphs, headings, code blocks, notes, conditionals, raw blocks),
//! emits them, parses back, strips spans, asserts equality.
//!
//! Direction: arbitrary TexinfoDoc → emit → parse → strip_spans → assert equal
//!
//! Characters stripped from paragraph text: `@`, `{`, `}`, control chars.
//! Code block content strips only null bytes.

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use texinfo::{
    Block, Conditional, Environment, HeadingKind, Inline, NoteCommand, RawCommand, Span, TexinfoDoc,
};

#[derive(Arbitrary, Debug)]
struct FuzzPara {
    text: String,
}

#[derive(Arbitrary, Debug)]
struct FuzzHeading {
    level: u8,
    text: String,
}

#[derive(Arbitrary, Debug)]
struct FuzzCode {
    content: String,
}

#[derive(Arbitrary, Debug)]
enum FuzzBlock {
    Para(FuzzPara),
    Heading(FuzzHeading),
    Code(FuzzCode),
    /// A paragraph with a note that holds a paragraph and a code block.
    Note { before: String, note: String, code: String, after: String },
    /// A paragraph, part of which is conditional.
    ConditionalText { before: String, inside: String, after: String },
    ConditionalHeading(FuzzHeading),
    Raw(FuzzCode),
}

fn text(s: &str) -> Option<Inline> {
    let text = sanitise_text(s);
    (!text.is_empty()).then_some(Inline::Text(text, Span::NONE))
}

fn paragraph(inlines: Vec<Inline>) -> Block {
    Block::Paragraph { inlines, span: Span::NONE }
}

fn heading(h: &FuzzHeading) -> Option<Block> {
    Some(Block::Heading {
        level: (h.level % 4) + 1,
        kind: HeadingKind::Numbered,
        inlines: vec![text(&h.text)?],
        span: Span::NONE,
    })
}

fn example(content: &str) -> Block {
    let content = sanitise_code(content);
    let children = if content.is_empty() {
        Vec::new()
    } else {
        vec![Block::Preformatted {
            inlines: vec![Inline::Text(format!("{content}\n"), Span::NONE)],
            span: Span::NONE,
        }]
    };
    Block::Environment {
        command: Environment::Example,
        argument: Vec::new(),
        children,
        span: Span::NONE,
    }
}

fn blocks(block: FuzzBlock) -> Option<Vec<Block>> {
    let argument = |start: bool| start.then(|| "A".to_string());
    Some(match block {
        FuzzBlock::Para(p) => vec![paragraph(vec![text(&p.text)?])],
        FuzzBlock::Heading(h) => vec![heading(&h)?],
        FuzzBlock::Code(c) => vec![example(&c.content)],
        FuzzBlock::Note { before, note, code, after } => vec![paragraph(vec![
            text(&before)?,
            Inline::Note {
                command: NoteCommand::Footnote,
                children: vec![paragraph(vec![text(&note)?]), example(&code)],
                span: Span::NONE,
            },
            text(&after)?,
        ])],
        FuzzBlock::ConditionalText { before, inside, after } => {
            let mark = |start| Inline::Conditional {
                command: Conditional::Set,
                argument: argument(start),
                span: Span::NONE,
            };
            let line_break = || Inline::SoftBreak { span: Span::NONE };
            vec![paragraph(vec![
                text(&before)?,
                line_break(),
                mark(true),
                text(&inside)?,
                line_break(),
                mark(false),
                text(&after)?,
            ])]
        }
        FuzzBlock::ConditionalHeading(h) => {
            let mark = |start| Block::Conditional {
                command: Conditional::Set,
                argument: argument(start),
                span: Span::NONE,
            };
            vec![mark(true), heading(&h)?, mark(false)]
        }
        FuzzBlock::Raw(c) => {
            let mut content = sanitise_code(&c.content);
            if !content.is_empty() {
                content.push('\n');
            }
            vec![Block::RawBlock {
                command: RawCommand::Html,
                argument: String::new(),
                content,
                span: Span::NONE,
            }]
        }
    })
}

fn sanitise_text(s: &str) -> String {
    // Strip characters that would be re-interpreted as Texinfo commands or structure.
    // Backslash is stripped because \input, \end etc. are TeX directives that the
    // Texinfo parser may handle specially.
    s.chars()
        .filter(|c| !matches!(*c, '\x00'..='\x1f' | '\x7f' | '@' | '{' | '}' | '\\'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitise_code(s: &str) -> String {
    // Code blocks end at @end example — strip @ and \r to avoid that.
    // Newlines are allowed but strip leading/trailing ones, which would
    // be Preformatted blocks of their own.
    let s: String = s.chars().filter(|c| !matches!(*c, '\x00' | '\x7f' | '@' | '\r')).collect();
    s.trim_matches('\n').to_string()
}

fuzz_target!(|input: Vec<FuzzBlock>| {
    let doc_blocks: Vec<Block> = input.into_iter().filter_map(blocks).flatten().collect();

    if doc_blocks.is_empty() {
        return;
    }

    let doc = TexinfoDoc { blocks: doc_blocks, span: Span::NONE };

    let texinfo_text = texinfo::emit(&doc);
    let (parsed, _diags) = texinfo::parse(&texinfo_text);

    let expected = doc.strip_spans();
    let got = parsed.strip_spans();

    assert_eq!(
        expected,
        got,
        "Texinfo roundtrip mismatch\n  emitted:\n{texinfo_text}"
    );
});
