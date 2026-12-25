#![no_main]

//! Trees of arbitrary literal text keep their text and structure when emitted and parsed.

use arbitrary::Arbitrary;
use dokuwiki::{Block, DokuwikiDoc, Emit, Inline, Parse, Span};
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
enum FuzzInline {
    Text(String),
    Bold(Vec<FuzzInline>),
    Italic(Vec<FuzzInline>),
    Underline(Vec<FuzzInline>),
    Strikethrough(Vec<FuzzInline>),
    Superscript(Vec<FuzzInline>),
    Subscript(Vec<FuzzInline>),
    Code(Vec<FuzzInline>),
    Footnote(Vec<FuzzInline>),
}

/// `open` holds the enclosing formats. DokuWiki can't nest one in itself, so only its content is
/// kept then.
fn build(nodes: &[FuzzInline], open: &mut Vec<u8>, out: &mut Vec<Inline>) {
    type Wrap = fn(Vec<Inline>, Span) -> Inline;
    for node in nodes {
        let (id, wrap, children): (u8, Wrap, _) = match node {
            FuzzInline::Text(s) => {
                let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                out.extend(Inline::literal(&s, false));
                continue;
            }
            FuzzInline::Bold(c) => (0, Inline::Bold, c),
            FuzzInline::Italic(c) => (1, Inline::Italic, c),
            FuzzInline::Underline(c) => (2, Inline::Underline, c),
            FuzzInline::Strikethrough(c) => (3, Inline::Strikethrough, c),
            FuzzInline::Superscript(c) => (4, Inline::Superscript, c),
            FuzzInline::Subscript(c) => (5, Inline::Subscript, c),
            FuzzInline::Code(c) => (6, Inline::Code, c),
            FuzzInline::Footnote(c) => (7, Inline::Footnote, c),
        };
        if open.contains(&id) {
            build(children, open, out);
            continue;
        }
        open.push(id);
        let mut content = Vec::new();
        build(children, open, &mut content);
        open.pop();
        out.push(wrap(content, Span::NONE));
    }
}

/// Joins text and literal text, which only differ in how they are protected.
fn describe(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        let (name, children) = match inline {
            Inline::Text(s, _) | Inline::Nowiki { content: s, .. } => {
                out.push_str(s);
                continue;
            }
            Inline::Bold(c, _) => ("bold", c),
            Inline::Italic(c, _) => ("italic", c),
            Inline::Underline(c, _) => ("underline", c),
            Inline::Strikethrough(c, _) => ("strikethrough", c),
            Inline::Superscript(c, _) => ("superscript", c),
            Inline::Subscript(c, _) => ("subscript", c),
            Inline::Code(c, _) => ("code", c),
            Inline::Footnote(c, _) => ("footnote", c),
            other => panic!("text became {other:?}"),
        };
        // Blanks are filtered from the text, so these can't come from it.
        out.push_str(&format!(" {name}( "));
        describe(children, out);
        out.push_str(" ) ");
    }
}

fuzz_target!(|nodes: Vec<FuzzInline>| {
    let mut inlines = Vec::new();
    build(&nodes, &mut Vec::new(), &mut inlines);
    let mut before = String::new();
    describe(&inlines, &mut before);
    if before.is_empty() {
        return;
    }
    let doc = DokuwikiDoc {
        blocks: vec![Block::Paragraph {
            inlines,
            span: Span::NONE,
        }],
    };
    let emitted = doc.emit();
    let (parsed, _) = DokuwikiDoc::parse(&emitted);
    let mut after = String::new();
    match parsed.blocks.as_slice() {
        [Block::Paragraph { inlines, .. }] => describe(inlines, &mut after),
        blocks => panic!("one paragraph became {blocks:?}"),
    }
    assert_eq!(
        before,
        after,
        "emitted as {:?}",
        String::from_utf8_lossy(&emitted)
    );
});
