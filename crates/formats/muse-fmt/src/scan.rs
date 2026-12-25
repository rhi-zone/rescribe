//! Byte-level helpers shared by the block and inline parsers and the writer.

use crate::ast::ColumnAlign;

pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r')
}

/// Whitespace, line break, or the edge of the text.
pub(crate) fn is_gap(b: Option<&u8>) -> bool {
    b.is_none_or(|&b| is_space(b) || b == b'\n')
}

/// The position of the `\n` ending the line that `from` is in, or the end.
pub(crate) fn line_end(input: &[u8], from: usize) -> usize {
    input[from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(input.len(), |p| from + p)
}

pub(crate) fn alnum_at(t: &[u8], i: usize) -> bool {
    match t.get(i) {
        None => false,
        Some(b) if b.is_ascii() => b.is_ascii_alphanumeric(),
        Some(_) => (i + 2..=(i + 4).min(t.len()))
            .find_map(|end| std::str::from_utf8(&t[i..end]).ok())
            .and_then(|s| s.chars().next())
            .is_some_and(char::is_alphanumeric),
    }
}

pub(crate) fn alnum_before(t: &[u8], i: usize) -> bool {
    match i.checked_sub(1).map(|p| t[p]) {
        None => false,
        Some(b) if b.is_ascii() => b.is_ascii_alphanumeric(),
        Some(_) => (i.saturating_sub(4)..i.saturating_sub(1))
            .rev()
            .find_map(|start| std::str::from_utf8(&t[start..i]).ok())
            .and_then(|s| s.chars().next_back())
            .is_some_and(char::is_alphanumeric),
    }
}

/// Length of the run of `b` starting at `i`.
pub(crate) fn run(t: &[u8], i: usize, b: u8) -> usize {
    t[i..].iter().take_while(|&&c| c == b).count()
}

pub(crate) fn skip_space(t: &[u8], mut i: usize) -> usize {
    while i < t.len() && is_space(t[i]) {
        i += 1;
    }
    i
}

/// `[1]` or `{1}` at `i`: returns the end of the marker.
pub(crate) fn note_marker(t: &[u8], i: usize) -> Option<usize> {
    let close = match t.get(i)? {
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    if !matches!(t.get(i + 1), Some(b'1'..=b'9')) {
        return None;
    }
    let digits = t[i + 1..].iter().take_while(|b| b.is_ascii_digit()).count();
    (t.get(i + 1 + digits) == Some(&close)).then_some(i + digits + 2)
}

/// An anchor's name after its `#`: returns the end of the name.
pub(crate) fn anchor_name(t: &[u8], i: usize) -> Option<usize> {
    if !t.get(i)?.is_ascii_alphabetic() {
        return None;
    }
    let len = t[i..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
        .count();
    is_gap(t.get(i + len)).then_some(i + len)
}

const IMAGE_EXTENSIONS: [&str; 9] = [
    ".eps", ".gif", ".jpg", ".jpeg", ".pbm", ".png", ".tiff", ".xbm", ".xpm",
];

fn has_image_extension(s: &str) -> bool {
    IMAGE_EXTENSIONS.iter().any(|e| s.ends_with(e))
}

/// Split a link target such as `a.png 50 r` into the image and its options.
/// `None` if the target isn't an image.
pub(crate) fn image_target(target: &str) -> Option<(&str, Option<&str>)> {
    if has_image_extension(target) {
        return Some((target, None));
    }
    let (at, _) = target
        .match_indices(' ')
        .find(|&(i, _)| has_image_extension(&target[..i]))?;
    let options = target[at..].trim();
    let rest = options.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.trim_start_matches(' ');
    let rest = rest.strip_prefix(['r', 'l', 'f']).unwrap_or(rest);
    let rest = rest.trim_start_matches(' ');
    (!options.is_empty() && matches!(rest, "" | "a90" | "a180" | "a270"))
        .then_some((&target[..at], Some(options)))
}

pub(crate) struct Tag<'t> {
    pub close: bool,
    /// Lowercase tag name, or the language code of a `<[code]>` tag.
    pub name: &'t [u8],
    pub is_language: bool,
    pub attrs: Vec<(&'t [u8], &'t [u8])>,
    pub end: usize,
}

impl<'t> Tag<'t> {
    pub fn plain(&self) -> bool {
        self.attrs.is_empty() && !self.is_language
    }

    /// The value of the only attribute this tag may have. `Err` if it has
    /// others.
    pub fn only_attr(&self, name: &str) -> Result<Option<&'t [u8]>, ()> {
        match self.attrs[..] {
            [] => Ok(None),
            [(n, value)] if n == name.as_bytes() => Ok(Some(value)),
            _ => Err(()),
        }
    }

    /// The `style` and `exact` of a `<literal>` tag. `None` if it has other
    /// attributes. Emacs Muse only checks whether `exact` is there.
    pub fn literal_attrs(&self) -> Option<(Option<&'t [u8]>, bool)> {
        let mut style = None;
        let mut exact = false;
        for &(name, value) in &self.attrs {
            match name {
                b"style" => style = Some(value),
                b"exact" => exact = true,
                _ => return None,
            }
        }
        Some((style, exact))
    }
}

/// Parse a tag at `i`, whatever its name. Tags don't span lines.
pub(crate) fn tag_at(t: &[u8], i: usize) -> Option<Tag<'_>> {
    if t.get(i) != Some(&b'<') {
        return None;
    }
    let close = t.get(i + 1) == Some(&b'/');
    let mut p = i + 1 + usize::from(close);
    if t.get(p) == Some(&b'[') {
        let start = p + 1;
        let len = t[start..]
            .iter()
            .take_while(|b| b.is_ascii_alphabetic() || **b == b'-')
            .count();
        let end = start + len;
        return (len > 0 && t[end..].starts_with(b"]>")).then(|| Tag {
            close,
            name: &t[start..end],
            is_language: true,
            attrs: Vec::new(),
            end: end + 2,
        });
    }
    let start = p;
    while t.get(p).is_some_and(u8::is_ascii_lowercase) {
        p += 1;
    }
    if p == start {
        return None;
    }
    let name = &t[start..p];
    let mut attrs = Vec::new();
    loop {
        let q = skip_space(t, p);
        match t.get(q)? {
            b'>' => {
                return Some(Tag {
                    close,
                    name,
                    is_language: false,
                    attrs,
                    end: q + 1,
                });
            }
            b'/' if name == b"br" && t.get(q + 1) == Some(&b'>') => {
                return Some(Tag {
                    close,
                    name,
                    is_language: false,
                    attrs,
                    end: q + 2,
                });
            }
            b if q > p && !close && (b.is_ascii_alphabetic()) => {
                let key = q;
                p = q;
                while t
                    .get(p)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-')
                {
                    p += 1;
                }
                if !t[p..].starts_with(b"=\"") {
                    return None;
                }
                let key = &t[key..p];
                let value = p + 2;
                p = value;
                while !matches!(t.get(p)?, b'"' | b'<' | b'>' | b'\n') {
                    p += 1;
                }
                if t[p] != b'"' {
                    return None;
                }
                attrs.push((key, &t[value..p]));
                p += 1;
            }
            _ => return None,
        }
    }
}

/// Every tag name the parser gives meaning to.
const TAG_NAMES: [&str; 34] = [
    "command", "include", "lisp", "markup", "perl", "php", "python", "biblio", "br", "center",
    "cite", "class", "code", "comment", "del", "div", "em", "example", "literal", "math", "play",
    "quote", "right", "ruby", "sc", "sf", "src", "strike", "strong", "sub", "sup", "verbatim",
    "verse", "contents",
];

/// Whether text at `i` could be read as the start of a tag.
pub(crate) fn could_be_tag(t: &[u8], i: usize) -> bool {
    let p = i + 1 + usize::from(t.get(i + 1) == Some(&b'/'));
    if t.get(p) == Some(&b'[') {
        return true;
    }
    let len = t[p.min(t.len())..]
        .iter()
        .take_while(|b| b.is_ascii_lowercase())
        .count();
    TAG_NAMES
        .iter()
        .any(|n| n.as_bytes() == &t[p.min(t.len())..][..len])
}

/// Tags holding uninterpreted content, with their closers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Raw {
    Verbatim,
    Code,
    Math,
    Literal,
    Cite,
    Ruby,
    /// Run by Emacs Muse while publishing.
    Evaluated,
}

const RAW: [(Raw, &str, &str); 12] = [
    (Raw::Verbatim, "verbatim", "</verbatim>"),
    (Raw::Code, "code", "</code>"),
    (Raw::Math, "math", "</math>"),
    (Raw::Literal, "literal", "</literal>"),
    (Raw::Cite, "cite", "</cite>"),
    (Raw::Ruby, "ruby", "</ruby>"),
    (Raw::Evaluated, "lisp", "</lisp>"),
    (Raw::Evaluated, "command", "</command>"),
    (Raw::Evaluated, "perl", "</perl>"),
    (Raw::Evaluated, "php", "</php>"),
    (Raw::Evaluated, "python", "</python>"),
    (Raw::Evaluated, "markup", "</markup>"),
];
/// The closer of a tag whose content Emacs Muse runs. Its `<ruby>` holds code,
/// unlike that of Text::Amuse.
pub(crate) fn evaluated_closer(name: &[u8]) -> Option<&'static str> {
    RAW.iter()
        .find(|r| matches!(r.0, Raw::Evaluated | Raw::Ruby) && r.1.as_bytes() == name)
        .map(|r| r.2)
}

pub(crate) fn contains(t: &[u8], s: &str) -> bool {
    t.windows(s.len()).any(|w| w == s.as_bytes())
}

const LINK_END: usize = RAW.len();
const CODE_END: usize = RAW.len() + 1;

/// Finds where uninterpreted spans and links end. Queries must come in
/// increasing position order; each search resumes from the last result, so all
/// of them together take linear time.
pub(crate) struct Closers<'t> {
    t: &'t [u8],
    /// The first match at or after the last query; `usize::MAX` if none.
    next: [Option<usize>; RAW.len() + 2],
}

impl<'t> Closers<'t> {
    pub fn new(t: &'t [u8]) -> Self {
        Closers {
            t,
            next: [None; RAW.len() + 2],
        }
    }

    fn find(
        &mut self,
        slot: usize,
        from: usize,
        hit: impl Fn(&[u8], usize) -> bool,
    ) -> Option<usize> {
        let found = match self.next[slot] {
            Some(p) if p >= from => p,
            _ => (from..self.t.len())
                .find(|&p| hit(self.t, p))
                .unwrap_or(usize::MAX),
        };
        self.next[slot] = Some(found);
        (found != usize::MAX).then_some(found)
    }

    /// The `=` closing code opened at `i`, if `i` can open and is closed.
    pub fn code_end(&mut self, i: usize) -> Option<usize> {
        let t = self.t;
        if t[i] != b'=' || alnum_before(t, i) || is_gap(t.get(i + 1)) || t[i + 1] == b'=' {
            return None;
        }
        self.find(CODE_END, i + 2, is_code_closer)
    }

    /// The raw element at `i`: its kind, tag, and the start of its closer.
    pub fn raw(&mut self, i: usize) -> Option<(Raw, Tag<'t>, usize, usize)> {
        let tag = tag_at(self.t, i)?;
        if tag.close || tag.is_language {
            return None;
        }
        let slot = RAW.iter().position(|r| r.1.as_bytes() == tag.name)?;
        let (kind, _, closer) = RAW[slot];
        let attr_ok = match kind {
            Raw::Literal => tag.literal_attrs().is_some(),
            Raw::Evaluated => true,
            Raw::Cite => tag.only_attr("type").is_ok(),
            Raw::Ruby | Raw::Verbatim | Raw::Code | Raw::Math => tag.attrs.is_empty(),
        };
        if !attr_ok {
            return None;
        }
        let at = self.find(slot, tag.end, |t, p| t[p..].starts_with(closer.as_bytes()))?;
        let kind = match kind {
            Raw::Ruby if !self.t[tag.end..at].contains(&b'|') => Raw::Evaluated,
            kind => kind,
        };
        Some((kind, tag, at, at + closer.len()))
    }

    /// For `[[` at `i`: the end of the target, and the start of the final `]]`.
    pub fn link(&mut self, i: usize) -> Option<(usize, usize)> {
        let t = self.t;
        if !t[i..].starts_with(b"[[") {
            return None;
        }
        let len = t[i + 2..]
            .iter()
            .position(|b| matches!(b, b'[' | b']' | b'\n'))?;
        let end = i + 2 + len;
        if len == 0 || t[end] != b']' {
            return None;
        }
        match t.get(end + 1)? {
            b']' => Some((end, end)),
            b'[' => Some((
                end,
                self.find(LINK_END, end + 2, |t, p| t[p..].starts_with(b"]]"))?,
            )),
            _ => None,
        }
    }

    /// The end of the code, raw element, link or other tag at `i`, which can't
    /// hold block or table syntax.
    pub fn opaque(&mut self, i: usize) -> Option<usize> {
        match self.t[i] {
            b'=' => self.code_end(i).map(|e| e + 1),
            b'<' => match self.raw(i) {
                Some(raw) => Some(raw.3),
                None => tag_at(self.t, i).map(|tag| tag.end),
            },
            b'[' => self.link(i).map(|l| l.1 + 2),
            _ => None,
        }
    }
}

pub(crate) fn is_code_closer(t: &[u8], p: usize) -> bool {
    t[p] == b'=' && p > 0 && !is_gap(t.get(p - 1)) && !alnum_at(t, p + 1)
}

/// The column separators of a table line: runs of `|` with whitespace or the
/// line's edge on both sides.
pub(crate) fn column_separators(line: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    if !line.contains(&b'|') {
        return found;
    }
    let mut closers = Closers::new(line);
    let mut i = 0;
    while i < line.len() {
        if line[i] == b'|' {
            let end = i + run(line, i, b'|');
            if is_gap(i.checked_sub(1).map(|p| &line[p])) && is_gap(line.get(end)) {
                found.push((i, end));
            }
            i = end;
        } else {
            i = closers.opaque(i).unwrap_or(i + 1);
        }
    }
    found
}

/// The `::` separating a term from its description.
pub(crate) fn definition_separator(line: &[u8]) -> Option<usize> {
    if !line.windows(2).any(|w| w == b"::") {
        return None;
    }
    let mut closers = Closers::new(line);
    let mut i = 0;
    while i < line.len() {
        if line[i] == b':' {
            let len = run(line, i, b':');
            if len == 2 && is_gap(i.checked_sub(1).map(|p| &line[p])) && is_gap(line.get(i + 2)) {
                return Some(i);
            }
            i += len;
        } else {
            i = closers.opaque(i).unwrap_or(i + 1);
        }
    }
    None
}

/// `|---+---|`
pub(crate) fn is_table_rule(line: &[u8]) -> bool {
    line.len() >= 3
        && line[0] == b'|'
        && line[line.len() - 1] == b'|'
        && line[1..line.len() - 1]
            .iter()
            .all(|b| matches!(b, b'-' | b'+'))
        && line.contains(&b'-')
}

pub(crate) fn is_table_caption(line: &[u8]) -> bool {
    line.len() >= 4 && line.starts_with(b"|+") && line.ends_with(b"+|")
}

/// `---`, `:---`, `---:`, `:---:` or `--- 30 ---`
pub(crate) fn column_align(cell: &[u8]) -> Option<ColumnAlign> {
    use ColumnAlign::*;
    let left = cell.first() == Some(&b':');
    let rest = &cell[usize::from(left)..];
    let right = rest.last() == Some(&b':');
    let inner = &rest[..rest.len() - usize::from(right)];
    let dashes = run(inner, 0, b'-');
    if dashes < 3 {
        return None;
    }
    if dashes == inner.len() {
        return Some(match (left, right) {
            (false, false) => Unspecified,
            (true, false) => Left,
            (false, true) => Right,
            (true, true) => Center,
        });
    }
    let end = inner.iter().rev().take_while(|&&b| b == b'-').count();
    if left || right || end < 3 {
        return None;
    }
    let number = inner[dashes..inner.len() - end].trim_ascii();
    if !number.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(number).ok()?.parse().ok().map(Width)
}
