//! HTML syntax output, shared by `emit` and the streaming `Writer`.

use std::io::Write;

use crate::ast::is_void_element;

/// Elements the parser puts in the list of active formatting elements.
pub(crate) fn is_formatting(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "b"
            | "big"
            | "code"
            | "em"
            | "font"
            | "i"
            | "nobr"
            | "s"
            | "small"
            | "strike"
            | "strong"
            | "tt"
            | "u"
    )
}

/// What the open element means for the syntax of its content.
#[derive(Clone, Copy, Default)]
struct Context {
    /// Content is not escaped (`<script>` and the like).
    raw: bool,
    /// Children are SVG or MathML elements, for which HTML's rules about
    /// particular tag names do not apply.
    foreign: bool,
    /// Nothing has been written into a `<pre>`, `<textarea>` or `<listing>`:
    /// the parser drops a newline here.
    drops_newline: bool,
    /// Whitespace must not be added.
    preserve: bool,
    /// Has no end tag.
    void: bool,
}

/// Escape for text (`quote == false`) or a double-quoted attribute value.
/// A literal CR would be read as LF, so it is written as a reference.
fn write_escaped(out: &mut impl Write, text: &str, quote: bool) -> std::io::Result<()> {
    let mut from = 0;
    for (i, b) in text.bytes().enumerate() {
        let escaped = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' if quote => "&quot;",
            b'\r' => "&#13;",
            _ => continue,
        };
        out.write_all(&text.as_bytes()[from..i])?;
        out.write_all(escaped.as_bytes())?;
        from = i + 1;
    }
    out.write_all(&text.as_bytes()[from..])
}

pub(crate) fn escaped(text: &str, quote: bool) -> String {
    let mut out = Vec::with_capacity(text.len());
    // Writing to a `Vec` cannot fail, and escaping keeps UTF-8 intact.
    let _ = write_escaped(&mut out, text, quote);
    String::from_utf8(out).unwrap_or_default()
}

/// Writes HTML syntax piece by piece. After an I/O error it writes nothing
/// more.
pub(crate) struct Serializer<W: Write> {
    out: W,
    open: Vec<Context>,
    /// `<plaintext>` was written: whatever follows is its text, so end tags
    /// are left out.
    plaintext: bool,
    failed: bool,
}

impl<W: Write> Serializer<W> {
    pub fn new(out: W) -> Self {
        Serializer {
            out,
            open: Vec::new(),
            plaintext: false,
            failed: false,
        }
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    fn put(&mut self, text: &str) {
        if !self.failed {
            self.failed = self.out.write_all(text.as_bytes()).is_err();
        }
    }

    fn put_escaped(&mut self, text: &str, quote: bool) {
        if !self.failed {
            self.failed = write_escaped(&mut self.out, text, quote).is_err();
        }
    }

    fn context(&self) -> Context {
        self.open.last().copied().unwrap_or_default()
    }

    /// Something is about to be written into the open element.
    fn touch(&mut self) {
        if let Some(context) = self.open.last_mut() {
            context.drops_newline = false;
        }
    }

    pub fn preserves_space(&self) -> bool {
        self.context().preserve
    }

    pub fn doctype(&mut self, name: &str, public_id: &str, system_id: &str) {
        self.put("<!DOCTYPE ");
        self.put(name);
        if !public_id.is_empty() {
            self.put(" PUBLIC ");
            self.put_quoted(public_id);
        } else if !system_id.is_empty() {
            self.put(" SYSTEM");
        }
        if !system_id.is_empty() {
            self.put(" ");
            self.put_quoted(system_id);
        }
        self.put(">");
    }

    /// Doctype identifiers have no escapes; one read from HTML contains at
    /// most one kind of quote.
    fn put_quoted(&mut self, id: &str) {
        let quote = if id.contains('"') { "'" } else { "\"" };
        self.put(quote);
        self.put(id);
        self.put(quote);
    }

    /// Write a start tag and open the element. [`Self::end`] must follow, for
    /// void elements too.
    pub fn start(&mut self, tag: &str, attrs: &[(String, String)], void: bool) {
        self.touch();
        self.put("<");
        self.put(tag);
        for (name, value) in attrs {
            self.put(" ");
            self.put(name);
            self.put("=\"");
            self.put_escaped(value, true);
            self.put("\"");
        }
        self.put(">");

        let is_html_annotation = tag == "annotation-xml"
            && attrs.iter().any(|(name, value)| {
                name == "encoding"
                    && (value.eq_ignore_ascii_case("text/html")
                        || value.eq_ignore_ascii_case("application/xhtml+xml"))
            });
        let parent = self.context();
        let foreign = parent.foreign || matches!(tag, "svg" | "math");
        let raw = !foreign
            && matches!(
                tag,
                "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext"
            );
        let drops_newline = !foreign && matches!(tag, "pre" | "textarea" | "listing");
        self.plaintext |= !foreign && tag == "plaintext";
        self.open.push(Context {
            raw,
            // Integration points: their content is HTML again.
            foreign: foreign
                && !is_html_annotation
                && !matches!(
                    tag,
                    "foreignObject" | "desc" | "title" | "mi" | "mo" | "mn" | "ms" | "mtext"
                ),
            drops_newline,
            preserve: parent.preserve || raw || drops_newline,
            void: void || (!foreign && is_void_element(tag)),
        });
    }

    pub fn end(&mut self, tag: &str) {
        let void = self.open.pop().is_some_and(|c| c.void);
        if !void && !self.plaintext {
            self.put("</");
            self.put(tag);
            self.put(">");
        }
    }

    /// Write text, which may be the continuation of a text node.
    pub fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let context = self.context();
        if context.drops_newline && text.starts_with('\n') {
            self.put("\n");
        }
        self.touch();
        if context.raw {
            self.put(text);
        } else {
            self.put_escaped(text, false);
        }
    }

    /// Write a comment. Content that would end it early, which no comment
    /// read from HTML has, is broken up with a space.
    pub fn comment(&mut self, content: &str) {
        self.touch();
        self.put("<!--");
        if content.starts_with('>') || content.starts_with("->") {
            self.put(" ");
        }
        let mut from = 0;
        for (i, _) in content.match_indices("--") {
            let after = &content[i + 2..];
            if after.starts_with('>') || after.starts_with("!>") {
                self.put(&content[from..i + 2]);
                self.put(" ");
                from = i + 2;
            }
        }
        self.put(&content[from..]);
        if content.ends_with("--!") {
            self.put(" ");
        }
        self.put("-->");
    }

    pub fn raw(&mut self, content: &str) {
        self.touch();
        self.put(content);
    }

    /// Start a new line at the given indentation.
    pub fn newline(&mut self, indent: usize) {
        self.put("\n");
        for _ in 0..indent {
            self.put("  ");
        }
    }
}
