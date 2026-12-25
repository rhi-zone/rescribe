//! Pandoc cannot read ANSI, so there is no oracle to compare with. These check
//! that the reader and writer APIs agree with each other on awkward input.

use ansi_fmt::{AnsiDoc, OwnedEvent, StreamingParser, Writer};
use rescribe_format_api::{Emit, Events, Parse};

const INPUTS: &[&[u8]] = &[
    b"",
    b"plain\ttext\r\nand \x08 controls\x07\r",
    b"\x1b[1mbold\x1b[0m \x1b[4:3;58;5;9mcurly\x1b[24m \x1b[38;2;255;128;0mrgb\x1b[m",
    b"\x1b[5A\x1b[3B\x1b[2C\x1b[4D\x1b[10;20H\x1b[;5f\x1b[2J\x1b[K\x1b[r",
    b"\x1b]8;;https://example.com\x07Click\x1b]8;;\x07 Hello\nWorld",
    b"\x1b",
    b"\x1b[",
    b"\x1b[1",
    b"\x1b[999999999999m",
    b"\x1b[38;5m",
    b"\x1b[48;2;999;999;999m",
    b"\x1b]",
    b"\x1b]8;;",
    b"\x1b]8;;http://x\x1b",
    b"\x1bX",
    b"\x1b\x1b\x1b",
    b"\x1b[?99z\x1b[1$r\x1b#8",
    b"\xff\xfe\xfd\xe6\x97",
    b"\x1b]0;\xff\x07",
];

#[test]
fn round_trip() {
    for input in INPUTS {
        let (doc, _) = AnsiDoc::parse(input);
        let (again, _) = AnsiDoc::parse(&doc.emit());
        assert_eq!(doc.strip_spans(), again.strip_spans(), "{input:?}");
    }
}

#[test]
fn apis_agree() {
    for input in INPUTS {
        let (doc, _) = AnsiDoc::parse(input);
        let events: Vec<OwnedEvent> = AnsiDoc::events(input).map(|e| e.into_owned()).collect();
        let from_ast: Vec<_> = doc.nodes.iter().map(|n| n.as_event()).collect();
        assert_eq!(events, from_ast, "{input:?}");

        let mut streamed = Vec::new();
        let mut parser = StreamingParser::new(|e| streamed.push(e));
        for byte in *input {
            parser.feed(std::slice::from_ref(byte));
        }
        parser.finish();
        assert_eq!(events, streamed, "{input:?}");

        let mut writer = Writer::new(Vec::new());
        for event in events {
            writer.write_event(event);
        }
        assert_eq!(writer.finish(), doc.emit(), "{input:?}");
    }
}
