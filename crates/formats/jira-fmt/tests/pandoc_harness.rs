//! Properties that must hold for any input, checked over a corpus that covers every construct,
//! and a comparison of its text with pandoc's reading if pandoc is installed.

use std::io::Write;
use std::process::{Command, Stdio};

use jira_fmt::{Emit, Event, Events, JiraDoc, Parse, StreamingParser, Writer, parse_str};

const SAMPLE: &str = r#"h1. Document *Title*

This is a paragraph with *bold*, _italic_, +underline+, -strikethrough-,
^superscript^, ~subscript~, ??citation??, {{mono *space*}} and {*}part{*}ly.
A break\\here, a dash -- and --- another, \*literal\*, &copy; (/) C:\dir.

[Example *x*|https://example.com|tip] [https://a.b/c_d] see https://a.b/c.
[^file name.txt] [#anchor] [~user] [mailto:a@b.c] {anchor:here} {toc:maxLevel=2}

!photo.png|thumbnail! !photo.png|align=right, vspace=4!

* one
*# two
*# three
lazy
** four
- dash

# {code:title=A.java|borderStyle=solid}
class A {}

{code}
# after

bq. A line of *quote*

{quote}
Quoted

|a|b|
{quote}

{panel:title=My Title|bgColor=#FFFFCE}
* x

{panel:title=inner}
y
{panel}
{panel}

||Header||Other||
|a \| b|[x|http://y.z]|
| |two
lines|
|* i
* j|{color:red}*red*{color}|

----
{noformat}
*raw*
{noformat} tail

{color:blue}
two lines
{color}
"#;

const MALFORMED: &[&str] = &[
    "",
    "   ",
    "*",
    "**",
    "|",
    "||",
    "| |",
    "|a|b\n|c|\n\nd",
    "|a||b|",
    "[",
    "[|",
    "[a|b]",
    "[http://a",
    "!",
    "!a",
    "{{",
    "}}",
    "{{a",
    "{",
    "{a",
    "{code",
    "{code:}",
    "{code}",
    "{code}{code}",
    "{code}\n\n\n{code}",
    "{color}a",
    "{color:red}a",
    "{quote}",
    "{quote}a",
    "{panel:title=a}{quote}b{panel}c",
    "{panel}{panel:}{panel}{panel}",
    "h1.",
    "h7. a",
    "bq.",
    "* ",
    "*** a\n* b\n# c",
    "# z|qix&\n##beta\n# gamma",
    "a\r\nb\r\n\r\nc",
    "*a _b* c_",
    "*a [b* c|http://d]",
    "{color:red}*a{color}*",
    "[a!|http://b] c!",
    "*{color:red}a\nb{color}*",
    r"a\",
    r"\\",
    r"a\\\\b \\\* c",
    "-- a\n--- b",
    "http://a.b* *http://c.d*",
    r#"C:\.git \$HOME \" \/ \:) \&copy; h1\. x"#,
    r"\\server\share a\\b\c \\\* \\\\ \\* x",
    r"a\\\\b\\ \\c\\",
    r"|a\\|b\\c|{{x|y}}|{{x\|y}}|",
    "[https://a.b|https://a.b|smart-link]",
    "{color:red}a\n\nb{color}",
    "{color:}a{color} {color}",
    "[a {color:red} b|http://c] d{color}",
    "{html}a[0]{html} {x} a|b \\{x} {x:1}{y}",
    "|{x}a|b{x}|{y:1}|{y:1}|",
    "a {html}\n<b>\n\n*c {code}{html} d",
    "{HTML}a",
    "Replace {id} with *the id* in /a/{id}/b",
    "The {html} macro is off.\n\nh1. Rest\n* a\n\n{HTML}*b*{HTML}\n\n{code}\nx",
    "|a {html}\n|\n\n{html}|b|\n|[a {html}|{html}|http://b]|c|",
    "!a{html}b!\n\n{HTML}*x*{HTML}",
    "[a|http://b{html}c]\n\n{HTML}*x*{HTML}",
    "* h1. a {html}\n\n* b{html} c\n* d",
    "!a{html}b! [a|http://b{html}c]\n\n{HTML}*x*{HTML}",
    "{CODE}{code}{CODE}{Quote}a{quote}b",
    "{noformat}{code}{Noformat}{noformat}",
    "-- a\n--- b\n---- c\n-----\n------ d",
    "* a\n-- b\n---- c\n----\n*- d\n- e",
    "* \n** a\n* b\n* \n** c",
    "** a\n*** b",
    "|* |* a\n* |",
    " h1. a\n bq.b\n ----",
    "|h1. a|bq. b\nc|\n|\n----\n|",
    "a* - b_ http://a.b/x_ _http://a.b_ *http://a.b.* http://c*",
    "*a http://b* c* {-}http://b-{-}",
    "{{*a* [b|http://c]}} {{{}a{}}}b x{{y}}z {{a }} {{}} {{{a}}}",
    "[{{a|b]}}|http://c] {{a}}{{b}}",
    r":-) :-( :-P :p :-p :-D ;-) :\) a:p",
    "&#42;a&#42; &#92;&#92; &#38;copy; {{&#125;}}",
    "[a [b] c|http://d] [0] [[x]|#y] [z",
];

fn check(input: &str) {
    let (doc, _) = parse_str(input);
    let out = doc.emit();
    let (again, _) = JiraDoc::parse(&out);
    assert_eq!(
        again.strip_spans(),
        doc.clone().strip_spans(),
        "{input:?} was written as {:?}",
        String::from_utf8_lossy(&out)
    );

    let mut writer = Writer::new(Vec::new());
    for event in JiraDoc::events(input.as_bytes()) {
        writer.write_event(event);
    }
    assert_eq!(writer.finish(), out, "writer and emit differ for {input:?}");

    let events: Vec<_> = JiraDoc::events(input.as_bytes())
        .map(Event::into_owned)
        .collect();
    let mut streamed = Vec::new();
    let mut parser = StreamingParser::new(|e| streamed.push(e));
    for byte in input.as_bytes() {
        parser.feed(&[*byte]);
    }
    parser.finish();
    assert_eq!(streamed, events, "chunked events differ for {input:?}");
}

#[test]
fn sample() {
    let (_, diagnostics) = parse_str(SAMPLE);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    check(SAMPLE);
}

#[test]
fn malformed() {
    MALFORMED.iter().for_each(|s| check(s));
}

#[test]
fn deep_and_repeated() {
    for s in [
        "*",
        "_",
        "[",
        "{{",
        "{",
        "|",
        "!",
        "{quote}",
        "{panel:a}",
        "{color:red}",
        "*_",
        "[#",
        "* ",
        "|a",
        "(",
        "{a:",
        "http://",
        "-",
        "\\",
        "{x}",
        "{x:1}",
        "{html}",
        "{html}\n",
        "{html:1}\n",
        "|[{html:1}|#a]",
        "{{a ",
        r"\\ ",
        r"\\a",
        "|{x:1}",
        "{x:1}{quote:}",
    ] {
        check(&s.repeat(3000));
        check(&format!("{}x", s.repeat(3000)));
    }
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

#[test]
fn text_agrees_with_pandoc() {
    let input = "h2. A *b* c\n\ntext {{d}} [e|http://f.g]\nh -- i\n\n* j\n** k\n\n|l|m|\n\nbq. n\n";
    let Ok(mut child) = Command::new("pandoc")
        .args(["-f", "jira", "-t", "plain"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return;
    };
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let ours: String = JiraDoc::events(input.as_bytes())
        .map(|e| match e {
            Event::Text(s) | Event::InlineCode(s) => s.into_owned(),
            Event::EnDash => "-".to_string(),
            _ => "\n".to_string(),
        })
        .collect();
    assert_eq!(
        words(&ours),
        words(&String::from_utf8_lossy(&output.stdout))
    );
}
