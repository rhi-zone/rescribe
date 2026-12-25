//! Recognizers for the markers that begin blocks, lists, rows and cells. The
//! parser uses them to find constructs, the writer to know what text has to be
//! escaped.

use crate::ast::{Align, BlockAttrs, PhraseKind, RowGroup, RowGroupKind, VAlign};

/// Lists nest at most this deep; a longer run of markers is text.
pub(crate) const MAX_LIST_DEPTH: usize = 32;

pub(crate) fn is_blank(s: &str) -> bool {
    s.bytes().all(|b| b == b' ' || b == b'\t')
}

/// Whether php-textile would use the class, id and language, rather than
/// ignore them.
pub(crate) fn are_valid(attrs: &BlockAttrs) -> bool {
    let only = |value: &Option<String>, others: &[u8]| {
        value.as_ref().is_none_or(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || others.contains(&b))
        })
    };
    only(&attrs.class, b" -_/[].:!") && only(&attrs.id, b"-_.:") && only(&attrs.lang, b"-_")
}

/// Whether the attributes can be written so that they are read back.
#[cfg(all(feature = "rescribe", feature = "writer-builder"))]
pub(crate) fn are_writable(attrs: &BlockAttrs) -> bool {
    let without = |value: &Option<String>, barred: &[char]| {
        value
            .as_ref()
            .is_none_or(|s| !s.is_empty() && !s.contains(barred))
    };
    without(&attrs.class, &['(', ')', '#', '\n', '\r'])
        && without(&attrs.id, &['(', ')', '\n', '\r'])
        && without(&attrs.lang, &['[', ']', '\n', '\r'])
        && without(&attrs.style, &['{', '}', '\n', '\r'])
}

/// Attributes read from the start of a string.
#[derive(Default)]
pub(crate) struct Scanned {
    pub attrs: BlockAttrs,
    pub used: usize,
    /// Where the last attribute starts, relative to the string.
    pub last_start: usize,
    pub colspan: Option<u32>,
    pub rowspan: Option<u32>,
}

/// Which attributes a construct accepts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Allow {
    /// Class, style, language.
    Basic,
    /// Also alignment and padding.
    Aligned,
    /// Also `\2` and `/2`.
    Cell,
}

/// Each bracketed attribute is scanned only up to a character it can't contain,
/// its own opening bracket among them, so repeated attempts stay linear.
pub(crate) fn scan_attrs(s: &str, allow: Allow) -> Scanned {
    let b = s.as_bytes();
    let mut out = Scanned::default();
    let mut i = 0;
    let attrs = &mut out.attrs;
    while i < b.len() {
        let start = i;
        let bracketed = |open: usize, close: u8| -> Option<usize> {
            let len = b[open + 1..]
                .iter()
                .position(|&c| c == close || c == b[open] || c == b'\n')?;
            (len > 0 && b[open + 1 + len] == close).then_some(open + 1 + len)
        };
        match b[i] {
            b'{' if attrs.style.is_none() => {
                let Some(end) = bracketed(i, b'}') else {
                    break;
                };
                attrs.style = Some(s[i + 1..end].to_string());
                i = end + 1;
            }
            b'[' if attrs.lang.is_none() => {
                let Some(end) = bracketed(i, b']') else {
                    break;
                };
                attrs.lang = Some(s[i + 1..end].to_string());
                i = end + 1;
            }
            b'(' => {
                // `(. ` is padding at the end of a signature.
                let padding = allow != Allow::Basic
                    && b.get(i + 1) == Some(&b'.')
                    && matches!(b.get(i + 2), Some(b' ' | b'.' | b':'));
                let class = if attrs.class.is_none() && attrs.id.is_none() && !padding {
                    bracketed(i, b')')
                } else {
                    None
                };
                if let Some(end) = class {
                    let (class, id) = match s[i + 1..end].split_once('#') {
                        None => (&s[i + 1..end], None),
                        Some((class, id)) => (class, Some(id.to_string())),
                    };
                    attrs.class = (!class.is_empty()).then(|| class.to_string());
                    attrs.id = id;
                    i = end + 1;
                } else if allow != Allow::Basic && attrs.indent_left < u8::MAX {
                    attrs.indent_left += 1;
                    i += 1;
                } else {
                    break;
                }
            }
            b')' if allow != Allow::Basic && attrs.indent_right < u8::MAX => {
                attrs.indent_right += 1;
                i += 1;
            }
            c @ (b'<' | b'>' | b'=') if allow != Allow::Basic && attrs.align.is_none() => {
                i += 1;
                attrs.align = Some(match c {
                    b'<' if b.get(i) == Some(&b'>') => {
                        i += 1;
                        Align::Justify
                    }
                    b'<' => Align::Left,
                    b'>' => Align::Right,
                    _ => Align::Center,
                });
            }
            c @ (b'^' | b'-' | b'~') if allow != Allow::Basic && attrs.valign.is_none() => {
                attrs.valign = Some(match c {
                    b'^' => VAlign::Top,
                    b'-' => VAlign::Middle,
                    _ => VAlign::Bottom,
                });
                i += 1;
            }
            c @ (b'\\' | b'/') if allow == Allow::Cell => {
                let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                let slot = if c == b'\\' {
                    &mut out.colspan
                } else {
                    &mut out.rowspan
                };
                let Ok(n) = s[i + 1..i + 1 + digits].parse() else {
                    break;
                };
                if slot.is_some() {
                    break;
                }
                *slot = Some(n);
                i += 1 + digits;
            }
            _ => break,
        }
        out.last_start = start;
    }
    out.used = i;
    out
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tag {
    Paragraph,
    Heading(u8),
    Quote { cite: Option<String> },
    Footnote(String),
    Code,
    Pre,
    Raw,
    Comment,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Signature {
    pub tag: Tag,
    pub attrs: BlockAttrs,
    pub extended: bool,
}

/// `tag attrs . [.] [:cite] space`; returns the signature and its length.
pub(crate) fn signature(s: &str) -> Option<(Signature, usize)> {
    let b = s.as_bytes();
    let (mut tag, len) = match b {
        [b'b', b'q', ..] => (Tag::Quote { cite: None }, 2),
        [b'b', b'c', ..] => (Tag::Code, 2),
        [b'p', b'r', b'e', ..] => (Tag::Pre, 3),
        [b'p', ..] => (Tag::Paragraph, 1),
        [b'h', d @ b'1'..=b'6', ..] => (Tag::Heading(d - b'0'), 2),
        [b'f', b'n', rest @ ..] => {
            let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 {
                return None;
            }
            (Tag::Footnote(s[2..2 + digits].to_string()), 2 + digits)
        }
        [b'#', b'#', b'#', ..] => (Tag::Comment, 3),
        _ if s.starts_with("notextile") => (Tag::Raw, 9),
        _ => return None,
    };
    let scanned = scan_attrs(&s[len..], Allow::Aligned);
    let mut i = len + scanned.used;
    if b.get(i) != Some(&b'.') {
        return None;
    }
    i += 1;
    let extended = b.get(i) == Some(&b'.');
    i += extended as usize;
    if let Tag::Quote { cite } = &mut tag
        && b.get(i) == Some(&b':')
    {
        let url = s[i + 1..].split([' ', '\t']).next().unwrap_or_default();
        if !url.is_empty() {
            *cite = Some(url.to_string());
            i += 1 + url.len();
        }
    }
    (b.get(i) == Some(&b' ')).then_some((
        Signature {
            tag,
            attrs: scanned.attrs,
            extended,
        },
        i + 1,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemKind {
    /// `*`
    Bullet,
    /// `#`
    Ordered,
    /// `;`
    Term,
    /// `:`
    Description,
}

impl ItemKind {
    /// Whether items of both kinds can be in the same list.
    pub fn same_list(self, other: Self) -> bool {
        self == other || self.is_definition() && other.is_definition()
    }

    pub fn is_definition(self) -> bool {
        matches!(self, ItemKind::Term | ItemKind::Description)
    }
}

pub(crate) struct Marker {
    pub level: usize,
    /// Given by the marker's last character.
    pub kind: ItemKind,
    pub number: Option<String>,
    pub attrs: BlockAttrs,
    pub used: usize,
}

/// `*`, `**`, `#`, `#5`, `#_`, `#*`, `;`, `::`, with attributes, then a space
/// or period.
pub(crate) fn list_marker(s: &str) -> Option<Marker> {
    let b = s.as_bytes();
    let level = b.iter().take_while(|c| b"*#;:".contains(c)).count();
    if level == 0 || level > MAX_LIST_DEPTH {
        return None;
    }
    let kind = match b[level - 1] {
        b'*' => ItemKind::Bullet,
        b'#' => ItemKind::Ordered,
        b';' => ItemKind::Term,
        _ => ItemKind::Description,
    };
    let mut i = level;
    if kind == ItemKind::Ordered {
        i += if b.get(i) == Some(&b'_') {
            1
        } else {
            b[i..].iter().take_while(|c| c.is_ascii_digit()).count()
        };
    }
    let number = (i > level).then(|| s[level..i].to_string());
    let scanned = scan_attrs(&s[i..], Allow::Basic);
    i += scanned.used;
    matches!(b.get(i), Some(b' ' | b'.')).then_some(Marker {
        level,
        kind,
        number,
        attrs: scanned.attrs,
        used: i + 1,
    })
}

/// The `- ` that begins an item of a RedCloth definition list, if the rest of
/// the block has a `:=`.
pub(crate) fn redcloth_marker(s: &str) -> Option<(BlockAttrs, usize)> {
    let dashes = s.bytes().take_while(|&c| c == b'-').count();
    if dashes == 0 {
        return None;
    }
    let scanned = scan_attrs(&s[dashes..], Allow::Basic);
    let mut i = dashes + scanned.used;
    if s.as_bytes().get(i) == Some(&b'.') {
        i += 1;
    }
    (s.as_bytes().get(i) == Some(&b' ')).then_some((scanned.attrs, i + 1))
}

/// `table attrs . summary`
pub(crate) fn table_signature(s: &str) -> Option<(BlockAttrs, Option<String>)> {
    let rest = s.strip_prefix("table")?;
    let scanned = scan_attrs(rest, Allow::Aligned);
    let summary = rest[scanned.used..].strip_prefix('.')?.trim();
    Some((
        scanned.attrs,
        (!summary.is_empty()).then(|| summary.to_string()),
    ))
}

/// `attrs. |` or `|`: the row's attributes, and the position of the first `|`.
pub(crate) fn row_start(s: &str) -> Option<(BlockAttrs, usize)> {
    if s.starts_with('|') {
        return Some((BlockAttrs::default(), 0));
    }
    if !s.starts_with(['.', '(', ')', '{', '[', '<', '>', '=', '^', '-', '~']) {
        return None;
    }
    let scanned = scan_attrs(s, Allow::Aligned);
    let mut i = scanned.used;
    if s.as_bytes().get(i) != Some(&b'.') {
        return None;
    }
    i += 1;
    if s.as_bytes().get(i) == Some(&b' ') {
        i += 1;
    }
    (s.as_bytes().get(i) == Some(&b'|')).then_some((scanned.attrs, i))
}

/// `|^.`, `|-.` or `|~.` alone on a line.
pub(crate) fn row_group(s: &str) -> Option<RowGroup> {
    let rest = s.strip_prefix('|')?;
    let kind = match rest.as_bytes().first()? {
        b'^' => RowGroupKind::Head,
        b'-' => RowGroupKind::Body,
        b'~' => RowGroupKind::Foot,
        _ => return None,
    };
    let scanned = scan_attrs(&rest[1..], Allow::Aligned);
    let tail = rest[1 + scanned.used..].strip_prefix('.')?;
    is_blank(tail).then_some(RowGroup {
        kind,
        attrs: scanned.attrs,
    })
}

/// `|=attrs. `; returns the attributes and the length.
pub(crate) fn caption_start(s: &str) -> Option<(BlockAttrs, usize)> {
    let rest = s.strip_prefix("|=")?;
    let scanned = scan_attrs(rest, Allow::Aligned);
    rest[scanned.used..]
        .starts_with(". ")
        .then_some((scanned.attrs, 2 + scanned.used + 2))
}

/// `|:spec. ...`; returns the specification.
pub(crate) fn columns(s: &str) -> Option<&str> {
    let rest = s.strip_prefix("|:")?;
    let scanned = scan_attrs(rest, Allow::Cell);
    let tail = &rest[scanned.used..];
    if !tail.starts_with('.') || !matches!(tail.as_bytes().get(1), Some(b' ' | b'|') | None) {
        return None;
    }
    Some(rest.trim_end().trim_end_matches('|'))
}

/// A cell's `_\2/3attrs. ` prefix; returns whether it is a header, the
/// attributes, and the length.
pub(crate) fn cell_start(s: &str) -> Option<(bool, Scanned, usize)> {
    let header = s.starts_with('_');
    let scanned = scan_attrs(&s[header as usize..], Allow::Cell);
    let i = header as usize + scanned.used;
    if i == 0 || s.as_bytes().get(i) != Some(&b'.') {
        return None;
    }
    match s.as_bytes().get(i + 1) {
        Some(b' ') => Some((header, scanned, i + 2)),
        None => Some((header, scanned, i + 1)),
        _ => None,
    }
}

/// Whether a row's last line, `s`, closes the row. `first` when the row begins
/// on it as well.
pub(crate) fn closes_row(s: &str, first: bool) -> bool {
    let s = s.trim_end_matches([' ', '\t']);
    let opening = match row_start(s) {
        Some((_, pipe)) if first => pipe + 1,
        _ => 0,
    };
    s.ends_with('|') && s.len() > opening
}

/// `:url ` at the start of a phrase delimited by `delimiter`; returns the
/// source URL and the length, if text follows.
pub(crate) fn phrase_cite<'t>(s: &'t str, delimiter: &str) -> Option<(&'t str, usize)> {
    let rest = s.strip_prefix(':')?;
    let len = rest.find(|c: char| matches!(c, ' ' | '\t'..='\r'))?;
    let url = &rest[..len];
    (url.chars().nth(1).is_some() && !url.ends_with(&delimiter[..1]) && len + 2 < s.len())
        .then_some((url, len + 2))
}

/// Whether `url` can be written as the source of a phrase.
pub(crate) fn is_phrase_cite(url: &str, kind: PhraseKind) -> bool {
    url.chars().nth(1).is_some() && !url.ends_with(&kind.delimiter()[..1])
}

/// `[alias]url` alone on a line.
pub(crate) fn link_alias(s: &str) -> Option<(&str, &str)> {
    let (name, url) = s.strip_prefix('[')?.split_once(']')?;
    let url = url.trim_end();
    let known = [
        "http:", "https:", "ftp:", "mailto:", "file:", "tel:", "callto:", "sftp:", "/",
    ]
    .iter()
    .any(|scheme| url.len() > scheme.len() && url.starts_with(scheme));
    (known && !name.is_empty() && !name.contains('[') && !url.contains([' ', '\t']))
        .then_some((name, url))
}

pub(crate) struct NoteStart {
    pub label: String,
    pub backlinks: Option<char>,
    pub attrs: BlockAttrs,
    pub used: usize,
}

/// `note#label. `
pub(crate) fn note_start(s: &str) -> Option<NoteStart> {
    let rest = s.strip_prefix("note#")?;
    let len = rest.find(|c: char| "%<*!@#^([{ \t.".contains(c))?;
    if len == 0 {
        return None;
    }
    let mut i = 5 + len;
    let backlinks = s[i..].chars().next().filter(|c| "*!^".contains(*c));
    i += backlinks.is_some() as usize;
    let scanned = scan_attrs(&s[i..], Allow::Basic);
    i += scanned.used;
    if s.as_bytes().get(i) == Some(&b'.') {
        i += 1;
    }
    matches!(s.as_bytes().get(i), Some(b' ' | b'\t')).then(|| NoteStart {
        label: rest[..len].to_string(),
        backlinks,
        attrs: scanned.attrs,
        used: i + 1,
    })
}

pub(crate) struct NoteListStart {
    pub attrs: BlockAttrs,
    pub start: Option<char>,
    pub backlinks: Option<char>,
    pub unreferenced: bool,
}

/// `notelist attrs [:start] [^!] [+] [.]` as a whole paragraph.
pub(crate) fn note_list(s: &str) -> Option<NoteListStart> {
    let rest = s.strip_prefix("notelist")?;
    let scanned = scan_attrs(rest, Allow::Aligned);
    let mut attrs = scanned.attrs;
    let mut rest = &rest[scanned.used..];
    let mut start = None;
    if let Some(after) = rest.strip_prefix(':') {
        let c = after.chars().next()?;
        start = Some(c);
        rest = &after[c.len_utf8()..];
    }
    let mut backlinks = rest.chars().next().filter(|c| "^!".contains(*c));
    rest = &rest[backlinks.is_some() as usize..];
    if attrs.valign == Some(VAlign::Top) {
        attrs.valign = None;
        backlinks = Some('^');
    }
    let unreferenced = rest.starts_with('+');
    rest = &rest[unreferenced as usize..];
    let rest = rest.strip_prefix('.').unwrap_or(rest);
    is_blank(rest).then_some(NoteListStart {
        attrs,
        start,
        backlinks,
        unreferenced,
    })
}

pub(crate) fn is_rule(s: &str) -> bool {
    s.len() >= 3 && s.bytes().all(|b| b == b'-')
}

/// Length of the character reference at the start of `s`, if there is one.
pub(crate) fn reference_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'&') {
        return None;
    }
    let from = 1 + (b.get(1) == Some(&b'#')) as usize;
    let len = b[from..]
        .iter()
        .take(32)
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    (len > 0 && b.get(from + len) == Some(&b';')).then_some(from + len + 1)
}

/// The character a reference (`&amp;`, `&#42;`, `&#x2a;`) stands for, if known.
pub(crate) fn decode_reference(s: &str) -> Option<char> {
    let name = s.strip_prefix('&')?.strip_suffix(';')?;
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|&c| c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "para" => '¶',
        "sect" => '§',
        "middot" => '·',
        "bull" => '•',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "sbquo" => '‚',
        "bdquo" => '„',
        "laquo" => '«',
        "raquo" => '»',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        _ => return None,
    })
}

/// Elements that a paragraph can't contain. php-textile's list also has `s`,
/// which is an inline element.
const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "div",
    "dl",
    "fieldset",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "template",
    "ul",
];

/// Elements that are part of a paragraph.
const INLINE_ELEMENTS: &[&str] = &[
    "a", "abbr", "acronym", "area", "audio", "b", "bdo", "br", "button", "canvas", "cite", "code",
    "command", "data", "datalist", "del", "dfn", "em", "embed", "i", "iframe", "img", "input",
    "ins", "kbd", "keygen", "label", "link", "map", "mark", "math", "meta", "meter", "noscript",
    "object", "output", "progress", "q", "ruby", "s", "samp", "script", "select", "small", "span",
    "strong", "sub", "sup", "svg", "textarea", "time", "var", "video", "wbr",
];

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// The element name at the start of a tag, and what follows it.
fn tag_name(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix('<')?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let len = rest
        .find(|c: char| c.is_ascii_whitespace() || "<>/".contains(c))
        .unwrap_or(rest.len());
    (len > 0).then(|| rest.split_at(len))
}

/// Whether an HTML tag, or `<pre>` element, is of a block element.
pub(crate) fn is_block_tag(html: &str) -> bool {
    tag_name(html).is_some_and(|(name, _)| is_one_of(name, BLOCK_ELEMENTS))
}

/// Whether a block that starts like this can be an HTML block, depending on the
/// rest.
pub(crate) fn starts_html_block(s: &str) -> bool {
    tag_name(s).is_some_and(|(name, _)| {
        is_one_of(name, &["br", "hr", "img"])
            || !is_one_of(name, BLOCK_ELEMENTS)
                && !is_one_of(name, INLINE_ELEMENTS)
                && !name.eq_ignore_ascii_case("notextile")
    })
}

/// Whether a whole block is HTML to pass through: nothing but `<br>`, `<hr>` and
/// `<img>`, or something between the tags of an element that is neither a block
/// nor an inline element.
pub(crate) fn is_html_block(s: &str) -> bool {
    let Some((name, after)) = tag_name(s).filter(|_| starts_html_block(s)) else {
        return false;
    };
    if s.split('\n').any(is_blank) {
        return false;
    }
    if s.ends_with('>')
        && !is_one_of(name, INLINE_ELEMENTS)
        && after.starts_with(|c: char| c == '>' || c.is_ascii_whitespace())
    {
        return true;
    }
    let mut rest = s;
    while let Some((name, after)) = tag_name(rest) {
        let Some(end) = after.find(['<', '>']) else {
            return false;
        };
        let known = is_one_of(name, &["br", "hr", "img"]);
        if !known || !after[end..].starts_with('>') {
            return false;
        }
        rest = &after[end + 1..];
    }
    rest.is_empty()
}

/// Whether `bc.` and its like would give back something else, since nothing can
/// be escaped there: a signature after a blank line ends the block, and a line
/// break at the start isn't content.
#[cfg(all(feature = "rescribe", feature = "writer-builder"))]
pub(crate) fn changes_verbatim(content: &str) -> bool {
    let lines: Vec<_> = content.trim_end_matches('\n').split('\n').collect();
    content.contains('\r')
        || lines
            .windows(2)
            .any(|w| is_blank(w[0]) && signature(w[1]).is_some())
        || lines.len() > 1 && lines[0].is_empty() && !is_blank(lines[1])
}

/// Whether HTML is a single tag, comment, `<pre>` element or character reference,
/// which is what stands for itself within text.
#[cfg(all(feature = "rescribe", feature = "writer-builder"))]
pub(crate) fn is_html_inline(s: &str) -> bool {
    if s.starts_with('&') {
        return reference_len(s) == Some(s.len());
    }
    let Some(rest) = s.strip_prefix('<') else {
        return false;
    };
    if let Some(rest) = rest.strip_prefix("!--") {
        return rest.find("-->").is_some_and(|i| i + 3 == rest.len());
    }
    if rest.starts_with("pre>") || rest.starts_with("pre ") {
        return rest.find("</pre>").is_some_and(|i| i + 6 == rest.len());
    }
    rest.trim_start_matches('/')
        .starts_with(|c: char| c.is_ascii_alphabetic())
        && rest.find(['<', '>']).is_some_and(|i| i + 1 == rest.len())
        && rest.ends_with('>')
}
