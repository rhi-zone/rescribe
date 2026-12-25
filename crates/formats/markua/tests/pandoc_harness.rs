//! Runs the fixture inputs through the readers and the writer. Pandoc cannot
//! read Markua, so there is no reference output to compare with.

use markua::{Emit, MarkuaDoc, OwnedMarkuaEvent, StreamingParser, events_str, parse_str};

#[test]
fn fixtures_round_trip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/markua");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path().join("input.markua");
        if !path.exists() {
            continue;
        }
        let input = std::fs::read_to_string(&path).unwrap();
        let (doc, _) = parse_str(&input);
        let output = String::from_utf8(doc.emit()).unwrap();
        let again: MarkuaDoc = parse_str(&output).0;
        assert_eq!(again.strip_spans(), doc.strip_spans(), "{}", path.display());

        let mut streamed: Vec<OwnedMarkuaEvent> = Vec::new();
        let mut parser = StreamingParser::new(|event| streamed.push(event));
        for chunk in input.as_bytes().chunks(7) {
            parser.feed(chunk);
        }
        parser.finish();
        let events: Vec<_> = events_str(&input).collect();
        assert_eq!(streamed, events, "{}", path.display());
        count += 1;
    }
    assert!(count > 0);
}
