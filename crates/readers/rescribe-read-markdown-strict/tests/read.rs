use rescribe_core::Node;
use rescribe_read_markdown_strict::parse;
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
fn list_start() {
    let blocks = blocks("7. a\n8. b\n");
    assert_eq!(blocks[0].props.get_int(prop::START), Some(7));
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
fn extensions_are_text() {
    for text in ["~~a~~", "$a$", "a[^1]"] {
        let blocks = blocks(text);
        assert_eq!(blocks[0].children.len(), 1, "{text}");
        assert_eq!(
            blocks[0].children[0].props.get_str(prop::CONTENT),
            Some(text)
        );
    }
    let table = blocks("| a |\n| - |\n");
    assert_eq!(table[0].kind.as_str(), node::PARAGRAPH);
    let list = blocks("- [ ] a\n");
    assert_eq!(list[0].children[0].props.get_bool(prop::CHECKED), None);
}
