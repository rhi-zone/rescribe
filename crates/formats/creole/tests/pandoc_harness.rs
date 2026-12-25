//! Compares the parser with pandoc's Creole reader. Needs `pandoc` on the
//! path, hence ignored by default.
//!
//! The samples stay within Creole 1.0: pandoc doesn't read the Additions.

use std::io::Write as _;
use std::process::{Command, Stdio};

use creole::{Block, Inline, parse};

const SAMPLES: &[&str] = &[
    "= Title =\n\nA paragraph with **bold**, //italic// and\n{{{code}}} on two lines.\n\n== Second\n",
    "See [[https://example.com|a link]], [[Page]] and {{image.png|alt text}} & http://a.b/c here.\\\\Next ~**line~**\n",
    "* one\n* two\n** nested **bold**\n*** deeper\n* three\n\n# first\n# second\n## under\n\n----\n",
    "|= Head 1 |= Head 2 |\n| Cell //A// | [[u|pipe]] |\n\n{{{\nif (x < y) {\n  **\n}\n}}}\n",
    "open **bold //both\n\nnext\n",
];

fn pandoc(input: &str) -> String {
    let mut child = Command::new("pandoc")
        .args(["-f", "creole", "-t", "html", "--wrap=preserve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run pandoc");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

/// Drop what differs only in how the two write HTML: table sections,
/// attributes other than targets and image text, and space around tags.
fn normalize(html: &str) -> String {
    let mut out = String::new();
    for (i, piece) in html.split('<').enumerate() {
        let (tag, text) = match piece.split_once('>') {
            Some(parts) if i > 0 => parts,
            _ => ("", piece),
        };
        let name = tag.split(' ').next().unwrap_or_default();
        if !tag.is_empty() && !matches!(name.trim_start_matches('/'), "thead" | "tbody") {
            out.push('<');
            out.push_str(name);
            for attribute in ["href", "src", "alt"] {
                if let Some((_, value)) = tag.split_once(&format!(" {attribute}=\"")) {
                    let value = value.split('"').next().unwrap_or_default();
                    out.push_str(&format!(" {attribute}={value}"));
                }
            }
            out.push('>');
        }
        out.push_str(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn blocks(blocks: &[Block], in_item: bool) -> String {
    blocks.iter().map(|b| block(b, in_item)).collect()
}

fn block(block: &Block, in_item: bool) -> String {
    match block {
        Block::Paragraph { inlines: i, .. } if in_item => inlines(i),
        Block::Paragraph { inlines: i, .. } => format!("<p>{}</p>", inlines(i)),
        Block::Heading {
            level, inlines: i, ..
        } => format!("<h{level}>{}</h{level}>", inlines(i)),
        Block::CodeBlock { content, .. } => {
            format!("<pre><code>{}</code></pre>", escape(content))
        }
        Block::List { ordered, items, .. } => {
            let tag = if *ordered { "ol" } else { "ul" };
            let items: String = items
                .iter()
                .map(|item| format!("<li>{}</li>", blocks(&item.blocks, true)))
                .collect();
            format!("<{tag}>{items}</{tag}>")
        }
        Block::Table { rows, .. } => {
            let mut out = String::from("<table>");
            for row in rows {
                out.push_str("<tr>");
                for cell in &row.cells {
                    let tag = if cell.is_header { "th" } else { "td" };
                    out.push_str(&format!("<{tag}>{}</{tag}>", inlines(&cell.inlines)));
                }
                out.push_str("</tr>");
            }
            out + "</table>"
        }
        Block::HorizontalRule(_) => "<hr />".into(),
        Block::Blockquote { .. } | Block::DefinitionList { .. } => {
            panic!("not in Creole 1.0: {block:?}")
        }
    }
}

fn inlines(inlines: &[Inline]) -> String {
    inlines.iter().map(inline).collect()
}

fn inline(inline: &Inline) -> String {
    match inline {
        Inline::Text(s, _) => escape(s),
        Inline::Bold(children, _) => format!("<strong>{}</strong>", inlines(children)),
        Inline::Italic(children, _) => format!("<em>{}</em>", inlines(children)),
        Inline::Code(s, _) => format!("<code>{}</code>", escape(s)),
        Inline::Link { url, children, .. } => {
            let text = if children.is_empty() {
                escape(url)
            } else {
                inlines(children)
            };
            format!("<a href=\"{url}\">{text}</a>")
        }
        Inline::Image { url, alt, .. } => {
            let alt = alt.as_deref().unwrap_or_default();
            format!("<img src=\"{url}\" alt=\"{alt}\" />")
        }
        Inline::LineBreak(_) => "<br />".into(),
        Inline::SoftBreak(_) => "\n".into(),
        other => panic!("not in Creole 1.0: {other:?}"),
    }
}

#[test]
#[ignore = "needs pandoc"]
fn same_structure_as_pandoc() {
    for input in SAMPLES {
        let ours = blocks(&parse(input).0.blocks, false);
        assert_eq!(normalize(&ours), normalize(&pandoc(input)), "{input}");
    }
}
