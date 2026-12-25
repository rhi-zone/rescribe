//! Pandoc writes ZimWiki but can't read it, so there is no oracle to compare
//! with; this only checks that every construct of the sample is recognized.

use rescribe_format_api::Parse;
use zimwiki::{Block, ZimwikiDoc};

#[test]
fn sample_has_every_block_kind() {
    let sample = include_str!("../../../../fixtures/zimwiki/oracle/input.zimwiki");
    let (doc, diagnostics) = ZimwikiDoc::parse(sample.as_bytes());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let has = |test: fn(&Block) -> bool| doc.blocks.iter().any(test);
    assert!(has(|b| matches!(b, Block::Heading { .. })));
    assert!(has(|b| matches!(b, Block::Paragraph { .. })));
    assert!(has(|b| matches!(b, Block::CodeBlock { .. })));
    assert!(has(|b| matches!(b, Block::List { .. })));
    assert!(has(|b| matches!(b, Block::Table { .. })));
    assert!(has(|b| matches!(b, Block::HorizontalRule { .. })));
}
