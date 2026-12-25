//! Inline parser. Works on one complete piece of text: a paragraph, heading, list item, table
//! cell, definition term or description, or link label.
//!
//! Openers are matched to closers through tables built in a single pass over the text
//! (tag partners through a stack, emphasis closers as sorted offsets), so no opener searches
//! ahead on its own. The predicates that decide what is markup are shared with the writer,
//! which escapes text for which they hold.

use crate::ast::{CodeTag, Diagnostic, Severity, Span};
use crate::entities::match_entity;
use crate::scan::{Atom, AtomKind, Tag, parse_tag, scan_all};
use crate::sink::{Sink, SpanKind, decode, is_blank, is_continued, is_space, trim_text};

/// Nesting beyond this is kept as text or unpaired tags, which bounds recursion here and in
/// everything that walks or drops the tree.
pub(crate) const MAX_DEPTH: usize = 48;

/// Elements whose tags are paired up. Others, and unpaired ones, are kept as single tags.
const PAIRED: &[&[u8]] = &[
    b"a", b"abbr", b"acronym", b"b", b"big", b"cite", b"code", b"del", b"dfn", b"em", b"font",
    b"i", b"ins", b"kbd", b"q", b"s", b"samp", b"small", b"span", b"strike", b"strong", b"sub",
    b"sup", b"tt", b"u", b"var", b"h1", b"h2", b"h3", b"h4", b"h5", b"h6",
];

const PROTOCOLS: &[&[u8]] = &[
    b"file", b"ftp", b"gopher", b"https", b"http", b"irc", b"mailto", b"news", b"nntp", b"telnet",
];

#[derive(Clone, Copy)]
pub(crate) struct Context {
    /// Anchors are recognized at the start of a line.
    pub anchors: bool,
    /// The text starts in the first column.
    pub at_line_start: bool,
    /// Links and automatic links are recognized; off inside a link label.
    pub links: bool,
    /// `!!` leaves the text, a heading, out of the table of contents.
    pub heading: bool,
}

impl Context {
    pub const PLAIN: Context = Context {
        anchors: false,
        at_line_start: false,
        links: true,
        heading: false,
    };
}

/// Parse `text`, which is at offset `base` of the input. `no_autolink` is the
/// `<noautolink>` state, which outlives a single piece of text.
pub(crate) fn parse_inline<'a, S: Sink<'a>>(
    text: &'a [u8],
    base: usize,
    context: Context,
    no_autolink: &mut bool,
    sink: &mut S,
) {
    let (start, end) = trim_text(text, 0, text.len());
    let atoms = scan_all(text, 0, false);
    let mut parser = Inline {
        text,
        base,
        context,
        no_autolink,
        sink,
        partners: pair_tags(text, &atoms),
        closers: find_closers(text, &atoms, end),
        atoms,
        next_atom: 0,
        line_end: 0,
        end,
    };
    parser.run(start, end, 0);
}

struct Inline<'a, 's, S> {
    text: &'a [u8],
    base: usize,
    context: Context,
    no_autolink: &'s mut bool,
    sink: &'s mut S,
    atoms: Vec<Atom>,
    /// Index of the first atom not before the current position.
    next_atom: usize,
    /// For each atom that is a paired opening tag, the index of its closing tag.
    partners: Vec<Option<usize>>,
    closers: Closers,
    /// End of the line most recently asked about; positions are visited in order.
    line_end: usize,
    end: usize,
}

/// Offsets at which each kind of emphasis could end.
#[derive(Default)]
pub(crate) struct Closers {
    bold: Vec<usize>,
    italic: Vec<usize>,
    code: Vec<usize>,
    bold_italic: Vec<usize>,
    bold_code: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
    Bold,
    Italic,
    Code,
    BoldItalic,
    BoldCode,
}

impl Closers {
    fn of(&self, kind: Emphasis) -> &[usize] {
        match kind {
            Emphasis::Bold => &self.bold,
            Emphasis::Italic => &self.italic,
            Emphasis::Code => &self.code,
            Emphasis::BoldItalic => &self.bold_italic,
            Emphasis::BoldCode => &self.bold_code,
        }
    }

    pub fn contains(&self, kind: Emphasis, i: usize) -> bool {
        self.of(kind).binary_search(&i).is_ok()
    }
}

/// The emphasis that the indicator at `i` opens, given that what precedes it allows one: its
/// kind, the length of the indicator, and the offset of the closing one. `limit` is the end of
/// the line.
pub(crate) fn emphasis_at(
    text: &[u8],
    closers: &Closers,
    i: usize,
    limit: usize,
) -> Option<(Emphasis, usize, usize)> {
    // The first closer that leaves at least one character of content.
    let closer = |kind: Emphasis, len: usize| {
        let inner = i + len;
        if inner >= limit || is_space(text[inner]) {
            return None;
        }
        let closers = closers.of(kind);
        let close = *closers.get(closers.partition_point(|&p| p <= inner))?;
        (close + len <= limit).then_some((kind, len, close))
    };
    let (single, double) = match text[i] {
        b'*' => return closer(Emphasis::Bold, 1),
        b'_' => (Emphasis::Italic, Emphasis::BoldItalic),
        b'=' => (Emphasis::Code, Emphasis::BoldCode),
        _ => return None,
    };
    let doubled = (text.get(i + 1) == Some(&text[i]))
        .then(|| closer(double, 2))
        .flatten();
    doubled.or_else(|| closer(single, 1))
}

/// What may follow a closing emphasis indicator.
pub(crate) fn ends_word(text: &[u8], i: usize, end: usize) -> bool {
    i >= end
        || is_space(text[i])
        || matches!(text[i], b',' | b'.' | b';' | b':' | b'!' | b'?' | b')')
        || (text[i] == b'\\' && text.get(i + 1).is_some_and(|&b| b == b'\n' || b == b'\r'))
}

pub(crate) fn find_closers(text: &[u8], atoms: &[Atom], end: usize) -> Closers {
    let mut closers = Closers::default();
    let mut atoms = atoms.iter().peekable();
    let mut i = 0;
    while i < end {
        while atoms.next_if(|a| a.start < i).is_some() {}
        if let Some(atom) = atoms.next_if(|a| a.start == i) {
            i = atom.end;
            continue;
        }
        let c = text[i];
        if matches!(c, b'*' | b'_' | b'=') && i > 0 && !is_space(text[i - 1]) {
            if ends_word(text, i + 1, end) {
                match c {
                    b'*' => closers.bold.push(i),
                    b'_' => closers.italic.push(i),
                    _ => closers.code.push(i),
                }
            } else if text[i + 1] == c && ends_word(text, i + 2, end) {
                match c {
                    b'_' => closers.bold_italic.push(i),
                    b'=' => closers.bold_code.push(i),
                    _ => {}
                }
            }
        }
        i += 1;
    }
    closers
}

fn pair_tags(text: &[u8], atoms: &[Atom]) -> Vec<Option<usize>> {
    let mut partners = vec![None; atoms.len()];
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut open_count = [0usize; PAIRED.len()];
    for (index, atom) in atoms.iter().enumerate() {
        if atom.kind != AtomKind::Tag {
            continue;
        }
        let Some(tag) = parse_tag(text, atom.start) else {
            continue;
        };
        let Some(name) = PAIRED.iter().position(|n| tag.is(n)) else {
            continue;
        };
        if tag.self_closing {
            continue;
        }
        if !tag.closing {
            open.push((name, index));
            open_count[name] += 1;
        } else if open_count[name] > 0 {
            while let Some((n, opener)) = open.pop() {
                open_count[n] -= 1;
                if n == name {
                    partners[opener] = Some(index);
                    break;
                }
            }
        }
    }
    partners
}

/// Whether what precedes `i` allows an emphasis indicator, an escape or an automatic link:
/// nothing, whitespace or `(`.
pub(crate) fn starts_word(text: &[u8], i: usize) -> bool {
    i == 0 || is_space(text[i - 1]) || text[i - 1] == b'('
}

/// The link at `i`: the end of its target, and the bounds of its label if it has one.
pub(crate) fn link_at(
    text: &[u8],
    i: usize,
    end: usize,
) -> Option<(usize, Option<(usize, usize)>)> {
    if !text[i..end].starts_with(b"[[") {
        return None;
    }
    let stop = |from: usize, stops: &[u8]| {
        (from..end)
            .find(|&j| stops.contains(&text[j]) || (text[j] == b'\n' && !is_continued(text, j)))
    };
    let url_end = stop(i + 2, b"[]")?;
    if url_end == i + 2 || text[url_end] != b']' {
        return None;
    }
    match text[url_end + 1..end] {
        [b']', ..] => Some((url_end, None)),
        [b'[', ..] => {
            let label_end = stop(url_end + 2, b"]")?;
            (!is_blank(&text[url_end + 2..label_end]) && text[label_end..end].starts_with(b"]]"))
                .then_some((url_end, Some((url_end + 2, label_end))))
        }
        _ => None,
    }
}

/// The end of what an escape placed before `i` protects, if anything there needs it.
/// `macro_end` gives the end of the variable at an offset.
pub(crate) fn escaped_end(
    text: &[u8],
    i: usize,
    end: usize,
    macro_end: impl FnOnce(usize) -> Option<usize>,
) -> Option<usize> {
    match *text[..end].get(i)? {
        b'%' => macro_end(i).filter(|&macro_end| macro_end <= end),
        b'[' if text[i..end].starts_with(b"[[") => Some(i + 2),
        b'@' => {
            let len = alnum_len(&text[i + 1..end]);
            (len > 0).then_some(i + 1 + len)
        }
        b if b.is_ascii_alphanumeric() => {
            Some(i + url_len(&text[i..end]).unwrap_or_else(|| alnum_len(&text[i..end])))
        }
        _ => None,
    }
}

/// If `source` is exactly one escape, such as `!WikiWord` or `&lt;`, the text it stands for.
pub fn escape_text(source: &str) -> Option<String> {
    match source {
        "\\\n" => return Some(String::new()),
        "%VBAR%" => return Some("|".to_string()),
        "%CARET%" => return Some("^".to_string()),
        _ => {}
    }
    let bytes = source.as_bytes();
    if let Some((len, c)) = match_entity(bytes) {
        return (len == bytes.len()).then(|| c.to_string());
    }
    let nop = parse_tag(bytes, 0).filter(|t| t.is(b"nop") && !t.closing);
    let protected = match nop {
        Some(tag) => tag.end,
        None if bytes.first() == Some(&b'!') && bytes.len() > 1 => 1,
        None => return None,
    };
    let end = escaped_end(bytes, protected, bytes.len(), |i| {
        let atoms = scan_all(&bytes[i..], i, false);
        atoms.first().filter(|a| a.start == i).map(|a| a.end)
    });
    (protected == bytes.len() || end == Some(bytes.len())).then(|| source[protected..].to_string())
}

impl<'a, S: Sink<'a>> Inline<'a, '_, S> {
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.base + start, self.base + end)
    }

    fn emit_text(&mut self, start: usize, end: usize) {
        if start < end {
            let span = self.span(start, end);
            self.sink.text(decode(&self.text[start..end]), span);
        }
    }

    /// The first atom at or after `i`, if it starts at `i`.
    fn atom_at(&mut self, i: usize) -> Option<(usize, Atom)> {
        while self.atoms.get(self.next_atom).is_some_and(|a| a.start < i) {
            self.next_atom += 1;
        }
        let atom = *self.atoms.get(self.next_atom)?;
        (atom.start == i).then_some((self.next_atom, atom))
    }

    fn end_of_line(&mut self, i: usize) -> usize {
        if self.line_end <= i {
            self.line_end = (i..self.end)
                .find(|&j| self.text[j] == b'\n' && !is_continued(self.text, j))
                .unwrap_or(self.end);
        }
        self.line_end
    }

    fn at_line_start(&self, i: usize) -> bool {
        match i.checked_sub(1) {
            Some(before) => self.text[before] == b'\n' && !is_continued(self.text, before),
            None => self.context.at_line_start,
        }
    }

    fn run(&mut self, start: usize, end: usize, depth: usize) {
        let text = self.text;
        let mut i = start;
        let mut pending = start;
        while i < end {
            // Each arm yields the end of the construct at `i`, after reporting `[pending, i)`
            // and the construct, or `None` for ordinary text.
            let next = match text[i] {
                b'\n' if !is_continued(text, i) => {
                    let mut text_end = i;
                    while text_end > pending && is_space(text[text_end - 1]) {
                        text_end -= 1;
                    }
                    self.emit_text(pending, text_end);
                    let mut next = i + 1;
                    while next < end && matches!(text[next], b' ' | b'\t' | b'\r') {
                        next += 1;
                    }
                    self.sink.soft_break(self.span(text_end, next));
                    Some(next)
                }
                b'\\' => self.backslash(pending, i, end),
                b'%' => self.variable(pending, i, end),
                b'<' => self.angle(pending, i, end, depth),
                b'*' | b'_' | b'=' if starts_word(text, i) => self.emphasis(pending, i, end, depth),
                b'[' if self.context.links => self.link(pending, i, end),
                b'!' if self.context.heading && text[i..end].starts_with(b"!!") => {
                    let len = text[i..end].iter().take_while(|&&b| b == b'!').count();
                    self.emit_text(pending, i);
                    let span = self.span(i, i + len);
                    self.sink.raw_inline(decode(&text[i..i + len]), span);
                    Some(i + len)
                }
                b'!' => self.escape(pending, i, end),
                b'&' => match_entity(&text[i..end]).map(|(len, c)| {
                    self.emit_text(pending, i);
                    let span = self.span(i, i + len);
                    let source = decode(&text[i..i + len]);
                    self.sink.escape(source, c.to_string().into(), span);
                    i + len
                }),
                b'#' if self.context.anchors && self.at_line_start(i) => {
                    self.anchor(pending, i, end)
                }
                b if b.is_ascii_alphanumeric() => match self.autolink(pending, i, end) {
                    Some(next) => Some(next),
                    None => {
                        i += alnum_len(&text[i..end]);
                        continue;
                    }
                },
                _ => None,
            };
            match next {
                Some(next) => {
                    i = next;
                    pending = next;
                }
                None => i += 1,
            }
        }
        self.emit_text(pending, end);
    }

    fn backslash(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        let (len, source, text) = match self.text[i + 1..end] {
            [b'\n', ..] => (2, "\\\n", ""),
            [b'\r', b'\n', ..] => (3, "\\\n", ""),
            // Written back as is, this would join whatever line comes to follow.
            [] if end == self.end => (1, "&#92;", "\\"),
            _ => return None,
        };
        self.emit_text(pending, i);
        let span = self.span(i, i + len);
        self.sink.escape(source.into(), text.into(), span);
        Some(i + len)
    }

    fn variable(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        let (_, atom) = self.atom_at(i)?;
        if atom.end > end {
            return None;
        }
        self.emit_text(pending, i);
        let source = decode(&self.text[i..atom.end]);
        let span = self.span(i, atom.end);
        match &*source {
            "%BR%" => self.sink.line_break(false, span),
            "%VBAR%" => self.sink.escape(source, "|".into(), span),
            "%CARET%" => self.sink.escape(source, "^".into(), span),
            _ => self.sink.raw_inline(source, span),
        }
        Some(atom.end)
    }

    fn angle(&mut self, pending: usize, i: usize, end: usize, depth: usize) -> Option<usize> {
        let (index, atom) = self.atom_at(i)?;
        if atom.end > end {
            return None;
        }
        self.emit_text(pending, i);
        if atom.kind != AtomKind::Tag {
            self.opaque(atom);
            return Some(atom.end);
        }
        let text = self.text;
        let source = decode(&text[i..atom.end]);
        let span = self.span(i, atom.end);
        let tag = parse_tag(text, i)?;

        if tag.is(b"nop") && !tag.closing {
            let next = self.escaped_end(atom.end, end).unwrap_or(atom.end);
            let span = self.span(i, next);
            self.sink
                .escape(decode(&text[i..next]), decode(&text[atom.end..next]), span);
            return Some(next);
        }
        if let Some(close) = self.partners[index]
            .map(|p| self.atoms[p])
            .filter(|close| close.end <= end && depth < MAX_DEPTH)
        {
            let span = self.span(i, close.end);
            let kind = match tag.name {
                _ if !tag.attrs.is_empty() => None,
                b"del" => Some(SpanKind::Strikethrough),
                b"sup" => Some(SpanKind::Superscript),
                b"sub" => Some(SpanKind::Subscript),
                b"u" => Some(SpanKind::Underline),
                _ => None,
            };
            if let Some(kind) = kind {
                self.sink.start_span(kind);
                self.run(atom.end, close.start, depth + 1);
                self.sink.end_span(kind, span);
            } else {
                let (name, attrs) = (decode(tag.name), decode(tag.attrs));
                self.sink.start_element(name.clone(), attrs.clone());
                self.run(atom.end, close.start, depth + 1);
                self.sink.end_element(name, attrs, span);
            }
            return Some(close.end);
        }
        if tag.is(b"br") && !tag.closing && tag.attrs.is_empty() {
            self.sink.line_break(true, span);
        } else if let Some((url, alt, attrs)) = image(tag) {
            self.sink.image(url, alt, attrs, span);
        } else if tag.is(b"noautolink") {
            *self.no_autolink = !tag.closing;
            self.sink.raw_inline(source, span);
        } else if tag.is(b"sticky") {
            self.sink.raw_inline(source, span);
        } else {
            self.sink.html(source, span);
        }
        Some(atom.end)
    }

    /// A comment or an element with raw content.
    fn opaque(&mut self, atom: Atom) {
        let text = &self.text[atom.start..atom.end];
        let span = self.span(atom.start, atom.end);
        let tag = parse_tag(text, 0);
        let name = tag.map_or("!--".into(), |t| decode(t.name));
        if !atom.closed {
            self.sink.diagnostic(unclosed(&name, span.start, span.end));
        }
        let code_tag = match tag {
            Some(tag) if tag.is(b"verbatim") => Some((tag, CodeTag::Verbatim)),
            Some(tag) if tag.is(b"pre") => Some((tag, CodeTag::Pre)),
            _ => None,
        };
        if let Some((tag, code_tag)) = code_tag {
            let close = text.iter().rposition(|&b| b == b'<');
            let end = close.filter(|_| atom.closed).unwrap_or(text.len());
            let content = decode(tag_content(&text[tag.end..end]));
            self.sink
                .verbatim(content, code_tag, decode(tag.attrs), span);
            return;
        }
        let mut source = decode(text);
        if !atom.closed {
            let source = source.to_mut();
            match tag {
                Some(_) => source.push_str(&format!("</{name}>")),
                None => source.push_str("-->"),
            }
        }
        if atom.kind == AtomKind::Html {
            self.sink.html(source, span);
        } else {
            self.sink.raw_inline(source, span);
        }
    }

    fn emphasis(&mut self, pending: usize, i: usize, end: usize, depth: usize) -> Option<usize> {
        let limit = self.end_of_line(i).min(end);
        let (kind, len, close) = emphasis_at(self.text, &self.closers, i, limit)?;
        if depth >= MAX_DEPTH {
            return None;
        }
        self.emit_text(pending, i);
        let (inner, next) = (i + len, close + len);
        let span = self.span(i, next);
        let content = &self.text[inner..close];
        let kind = match kind {
            Emphasis::Code => {
                self.sink.code(decode(content), span);
                return Some(next);
            }
            Emphasis::BoldCode => {
                self.sink.bold_code(decode(content), span);
                return Some(next);
            }
            Emphasis::Bold => SpanKind::Bold,
            Emphasis::Italic => SpanKind::Italic,
            Emphasis::BoldItalic => SpanKind::BoldItalic,
        };
        self.sink.start_span(kind);
        self.run(inner, close, depth + 1);
        self.sink.end_span(kind, span);
        Some(next)
    }

    fn link(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        let (url_end, label) = link_at(self.text, i, end)?;
        self.emit_text(pending, i);
        let next = label.map_or(url_end, |(_, label_end)| label_end) + 2;
        let mut url = decode(&self.text[i + 2..url_end]);
        if url.contains("\\\n") {
            url = url.replace("\\\n", "").into();
        }
        self.sink.start_link(url.clone());
        if let Some((start, label_end)) = label {
            parse_inline(
                &self.text[start..label_end],
                self.base + start,
                Context {
                    links: false,
                    ..Context::PLAIN
                },
                self.no_autolink,
                self.sink,
            );
        }
        self.sink.end_link(url, self.span(i, next));
        Some(next)
    }

    fn escape(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        let before_variable = self.text.get(i + 1) == Some(&b'%');
        if !before_variable && !starts_word(self.text, i) {
            return None;
        }
        let next = self.escaped_end(i + 1, end)?;
        self.emit_text(pending, i);
        let span = self.span(i, next);
        self.sink.escape(
            decode(&self.text[i..next]),
            decode(&self.text[i + 1..next]),
            span,
        );
        Some(next)
    }

    fn escaped_end(&mut self, i: usize, end: usize) -> Option<usize> {
        let text = self.text;
        escaped_end(text, i, end, |i| self.atom_at(i).map(|(_, atom)| atom.end))
    }

    fn anchor(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        let next = i + 1 + wiki_word_len(&self.text[i + 1..end])?;
        self.emit_text(pending, i);
        let span = self.span(i, next);
        self.sink.anchor(decode(&self.text[i + 1..next]), span);
        Some(next)
    }

    fn autolink(&mut self, pending: usize, i: usize, end: usize) -> Option<usize> {
        if !self.context.links {
            return None;
        }
        let (kind, len) = autolink_at(self.text, i, end, *self.no_autolink)?;
        self.emit_text(pending, i);
        let span = self.span(i, i + len);
        let word = decode(&self.text[i..i + len]);
        match kind {
            Autolink::Url => self.sink.autolink(word, false, span),
            Autolink::Email => self.sink.autolink(word, true, span),
            Autolink::WikiWord => self.sink.wiki_word(word, span),
        }
        Some(i + len)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Autolink {
    Url,
    Email,
    WikiWord,
}

/// The automatic link starting at the letter or digit at `i`, and its length.
pub(crate) fn autolink_at(
    text: &[u8],
    i: usize,
    end: usize,
    no_wiki_words: bool,
) -> Option<(Autolink, usize)> {
    let rest = &text[i..end];
    let starts_word = starts_word(text, i);
    if (starts_word || matches!(text[i - 1], b'-' | b'*' | b'|'))
        && let Some(len) = url_len(rest)
    {
        return Some((Autolink::Url, len));
    }
    if !starts_word {
        return None;
    }
    if let Some(len) = email_len(rest) {
        return Some((Autolink::Email, len));
    }
    let len = topic_len(rest).filter(|_| !no_wiki_words)?;
    Some((Autolink::WikiWord, len))
}

pub(crate) fn unclosed(tag: &str, start: usize, end: usize) -> Diagnostic {
    Diagnostic {
        span: Span::new(start, end),
        severity: Severity::Warning,
        message: format!("<{tag} is never closed; it extends to the end of the input"),
        code: "twiki::unclosed-tag",
    }
}

/// Content of a raw element without the line ends that belong to its tags.
pub(crate) fn tag_content(content: &[u8]) -> &[u8] {
    let content = match content {
        [b'\r', b'\n', rest @ ..] | [b'\n', rest @ ..] => rest,
        _ => content,
    };
    let indent = content
        .iter()
        .rev()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    match content[..content.len() - indent] {
        [] => &[],
        [ref rest @ .., b'\r', b'\n'] | [ref rest @ .., b'\n'] => rest,
        _ => content,
    }
}

/// Source, alternative text and other attributes of an `<img>` tag. One without `src` isn't an
/// image and stays an HTML tag.
#[allow(clippy::type_complexity)]
fn image(tag: Tag<'_>) -> Option<(String, String, Vec<(String, String)>)> {
    if !tag.is(b"img") || tag.closing {
        return None;
    }
    let mut attrs = parse_attributes(&decode(tag.attrs));
    let mut take = |name: &str| {
        let index = attrs
            .iter()
            .position(|(n, _)| n.eq_ignore_ascii_case(name))?;
        Some(attrs.remove(index).1)
    };
    let url = take("src")?;
    let alt = take("alt").unwrap_or_default();
    Some((url, alt, attrs))
}

/// Split the source of a tag's attributes into names and values. Entities stay undecoded; an
/// attribute without a value gets an empty one.
pub fn parse_attributes(source: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let mut rest = source.trim_start();
    while !rest.is_empty() {
        let name_len = rest
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let name = &rest[..name_len];
        rest = rest[name_len..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (start, len) = match quote {
                Some(q) => (1, after[1..].find(q).unwrap_or(after.len() - 1)),
                None => (
                    0,
                    after
                        .find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(after.len()),
                ),
            };
            value = &after[start..start + len];
            rest = after.get(2 * start + len..).unwrap_or("").trim_start();
        }
        if !name.is_empty() {
            attrs.push((name.to_string(), value.to_string()));
        }
    }
    attrs
}

fn run_len(bytes: &[u8], accept: impl Fn(u8) -> bool) -> usize {
    bytes
        .iter()
        .position(|&b| !accept(b))
        .unwrap_or(bytes.len())
}

/// Length of the word at the start of `bytes`; non-ASCII characters count as letters.
pub(crate) fn alnum_len(bytes: &[u8]) -> usize {
    run_len(bytes, |b| b.is_ascii_alphanumeric() || b >= 0x80)
}

pub(crate) fn url_len(bytes: &[u8]) -> Option<usize> {
    let scheme = scheme_len(bytes)?;
    let mut end = scheme + run_len(&bytes[scheme..], |b| !is_space(b) && !b"<>\"".contains(&b));
    while end > scheme && b"*.,!?;:)|".contains(&bytes[end - 1]) {
        end -= 1;
    }
    (end >= scheme + 2).then_some(end)
}

pub(crate) fn email_len(bytes: &[u8]) -> Option<usize> {
    let local = run_len(bytes, |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
    });
    if local == 0 || bytes.get(local) != Some(&b'@') {
        return None;
    }
    let domain = &bytes[local + 1..];
    let mut len = run_len(domain, |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
    });
    while len > 0 && matches!(domain[len - 1], b'.' | b'-') {
        len -= 1;
    }
    let dot = domain[..len].iter().rposition(|&b| b == b'.')?;
    let tld = &domain[dot + 1..len];
    let end = local + 1 + len;
    (dot > 0
        && tld.len() >= 2
        && tld.iter().all(u8::is_ascii_alphabetic)
        && ends_word(bytes, end, bytes.len()))
    .then_some(end)
}

/// Length of the WikiWord at the start of `bytes`: capitals, then lowercase letters or
/// digits, then capitals, then any alphanumerics.
pub(crate) fn wiki_word_len(bytes: &[u8]) -> Option<usize> {
    let upper = run_len(bytes, |b| b.is_ascii_uppercase());
    let lower = run_len(&bytes[upper..], |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit()
    });
    let upper2 = run_len(&bytes[upper + lower..], |b| b.is_ascii_uppercase());
    if upper == 0 || lower == 0 || upper2 == 0 {
        return None;
    }
    let rest = upper + lower + upper2;
    let end = rest + run_len(&bytes[rest..], |b| b.is_ascii_alphanumeric());
    (!bytes.get(end).is_some_and(|&b| b >= 0x80)).then_some(end)
}

/// Length of the topic reference at the start of `bytes`: a WikiWord, optionally preceded by
/// web names and followed by an anchor.
pub(crate) fn topic_len(bytes: &[u8]) -> Option<usize> {
    let mut found = None;
    let mut i = 0;
    while bytes.get(i).is_some_and(u8::is_ascii_uppercase) {
        if let Some(len) = wiki_word_len(&bytes[i..]) {
            found = Some(i + len);
        }
        let name = run_len(&bytes[i..], |b| b.is_ascii_alphanumeric() || b == b'_');
        if bytes.get(i + name) != Some(&b'.') {
            break;
        }
        i += name + 1;
    }
    let end = found?;
    let anchor = match bytes.get(end..end + 2) {
        Some(&[b'#', b]) if b.is_ascii_alphabetic() || b == b'_' => {
            1 + run_len(&bytes[end + 1..], |b| {
                b.is_ascii_alphanumeric() || b == b'_'
            })
        }
        _ => 0,
    };
    Some(end + anchor)
}

/// The text TWiki shows for a [`crate::Inline::WikiWord`]: the topic name without its web, or
/// the web's name for its home page.
pub fn wiki_word_label(word: &str) -> &str {
    let (web, topic) = match word.rsplit_once('.') {
        Some((web, topic)) => (web, topic),
        None => return word,
    };
    if topic == "WebHome" {
        web.rsplit('.').next().unwrap_or(web)
    } else {
        topic
    }
}

/// Length of the protocol and colon at the start of `bytes`.
pub(crate) fn scheme_len(bytes: &[u8]) -> Option<usize> {
    PROTOCOLS
        .iter()
        .find(|p| bytes.starts_with(p) && bytes.get(p.len()) == Some(&b':'))
        .map(|p| p.len() + 1)
}
