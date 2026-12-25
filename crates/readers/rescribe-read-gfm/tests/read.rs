use rescribe_core::Node;
use rescribe_read_gfm::parse;
use rescribe_std::{node, prop};

fn blocks(input: &str) -> Vec<Node> {
    parse(input).unwrap().value.content.children
}

#[test]
fn urls_and_titles() {
    let blocks = blocks("[a](https://b:80/c:d \"e: f\") ![g](https://h/i.png \"j\")\n");
    let link = &blocks[0].children[0];
    assert_eq!(link.props.get_str(prop::URL), Some("https://b:80/c:d"));
    assert_eq!(link.props.get_str(prop::TITLE), Some("e: f"));
    let image = &blocks[0].children[2];
    assert_eq!(image.props.get_str(prop::URL), Some("https://h/i.png"));
    assert_eq!(image.props.get_str(prop::ALT), Some("g"));
    assert_eq!(image.props.get_str(prop::TITLE), Some("j"));
}

#[test]
fn table_alignment_and_header() {
    let blocks = blocks("| a | b |\n| :- | -: |\n| c | d |\n");
    let table = &blocks[0];
    assert_eq!(table.props.get_str("column_alignments"), Some("left,right"));
    let kinds = |row: &Node| -> Vec<String> {
        assert_eq!(row.kind.as_str(), node::TABLE_ROW);
        let cells = row.children.iter();
        cells.map(|c| c.kind.as_str().to_string()).collect()
    };
    assert_eq!(table.children.len(), 2);
    assert_eq!(kinds(&table.children[0]), [node::TABLE_HEADER; 2]);
    assert_eq!(kinds(&table.children[1]), [node::TABLE_CELL; 2]);
}

#[test]
fn lists() {
    let blocks = blocks("7. a\n8. b\n\n- [x] c\n- [ ] d\n- e\n");
    assert_eq!(blocks[0].props.get_int(prop::START), Some(7));
    let checked = blocks[1].children.iter();
    let checked: Vec<_> = checked.map(|i| i.props.get_bool(prop::CHECKED)).collect();
    assert_eq!(checked, [Some(true), Some(false), None]);
}

#[test]
fn punctuation_is_unchanged() {
    let text = "\"a\" 'b' -- c --- d... e";
    let blocks = blocks(text);
    assert_eq!(
        blocks[0].children[0].props.get_str(prop::CONTENT),
        Some(text)
    );
}

#[test]
fn other_dialects_constructs_are_text() {
    for text in ["$a$", "$$a$$", "a[^1]"] {
        let blocks = blocks(text);
        assert_eq!(blocks[0].children.len(), 1, "{text}");
        assert_eq!(
            blocks[0].children[0].props.get_str(prop::CONTENT),
            Some(text)
        );
    }
    let kinds: Vec<_> = blocks("---\na: b\n---\n\nc\n: d\n")
        .iter()
        .map(|b| b.kind.as_str().to_string())
        .collect();
    assert_eq!(
        kinds,
        [node::HORIZONTAL_RULE, node::HEADING, node::PARAGRAPH]
    );
}
