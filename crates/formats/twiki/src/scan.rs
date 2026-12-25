//! Finding the constructs whose content is opaque to the rest of the syntax: variables
//! (`%NAME{...}%`), comments, HTML tags, elements with raw content, and `|>> ... <<|` cells.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtomKind {
    Macro,
    /// A comment, or an element such as `<script>` whose content isn't text.
    Html,
    /// `<verbatim>`, `<pre>` or `<literal>` with its content.
    Protected,
    Tag,
    /// `>> ... <<` between the bars of a table cell.
    Cell,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Atom {
    pub kind: AtomKind,
    pub start: usize,
    pub end: usize,
    /// False for a comment or element that runs to the end of the input for lack of an end.
    pub closed: bool,
}

/// Elements whose content isn't TWiki markup. TWiki sets them aside before anything else,
/// wherever they start; one that is never closed extends to the end.
const RAW_ELEMENTS: &[(&[u8], AtomKind)] = &[
    (b"verbatim", AtomKind::Protected),
    (b"pre", AtomKind::Protected),
    (b"literal", AtomKind::Protected),
    (b"script", AtomKind::Html),
    (b"style", AtomKind::Html),
    (b"textarea", AtomKind::Html),
];

#[derive(Clone, Copy)]
struct Opaque {
    kind: AtomKind,
    start: usize,
    /// Element name; empty for a comment.
    name: &'static [u8],
}

/// Resumable scanner. Variables nest and are matched innermost first, as TWiki expands them.
#[derive(Default)]
pub(crate) struct Scan {
    pub atoms: Vec<Atom>,
    macro_starts: VecDeque<usize>,
    cell_starts: VecDeque<usize>,
    opaque: Option<Opaque>,
    /// The text is a table row, in which `|>>` opens a multi-line cell.
    pub cells: bool,
}

impl Scan {
    /// Start of the outermost construct that is still open.
    pub fn open_since(&self) -> Option<usize> {
        let opaque = self.opaque.as_ref().map(|o| &o.start);
        [self.macro_starts.front(), self.cell_starts.front(), opaque]
            .into_iter()
            .flatten()
            .min()
            .copied()
    }

    pub fn in_cell(&self) -> bool {
        !self.cell_starts.is_empty()
    }

    /// Give up on a variable or cell that was opened before `limit`. Returns its start, and
    /// whether it is a cell.
    pub fn abandon_before(&mut self, limit: usize) -> Option<(usize, bool)> {
        if self.macro_starts.front().is_some_and(|&s| s < limit) {
            return self.macro_starts.pop_front().map(|s| (s, false));
        }
        if self.cell_starts.front().is_some_and(|&s| s < limit) {
            return self.cell_starts.pop_front().map(|s| (s, true));
        }
        None
    }

    /// The input ends at `end`, and with it a comment or raw element that is open.
    pub fn finish(&mut self, end: usize) {
        if let Some(opaque) = self.opaque.take() {
            self.atoms.push(Atom {
                kind: opaque.kind,
                start: opaque.start,
                end,
                closed: false,
            });
        }
    }

    fn close(&mut self, kind: AtomKind, start: usize, end: usize) {
        self.atoms.push(Atom {
            kind,
            start,
            end,
            closed: true,
        });
    }

    /// Scan `bytes`, whose first byte is at offset `base`. No token spans two calls when each
    /// call ends at a line end.
    pub fn run(&mut self, bytes: &[u8], base: usize) {
        let mut i = 0;
        while i < bytes.len() {
            if let Some(Opaque { kind, start, name }) = self.opaque {
                let end = if name.is_empty() {
                    find(bytes, i, b"-->").map(|p| p + 3)
                } else {
                    find_close(bytes, i, name).found()
                };
                let Some(end) = end else { return };
                self.opaque = None;
                self.close(kind, start, base + end);
                i = end;
                continue;
            }
            match bytes[i] {
                b'%' => {
                    let name_end = macro_name_end(bytes, i + 1);
                    match bytes.get(name_end) {
                        Some(b'%') if name_end > i + 1 => {
                            self.close(AtomKind::Macro, base + i, base + name_end + 1);
                            i = name_end + 1;
                        }
                        Some(b'{') if name_end > i + 1 => {
                            self.macro_starts.push_back(base + i);
                            i = name_end + 1;
                        }
                        _ => i = name_end.max(i + 1),
                    }
                }
                b'}' if bytes.get(i + 1) == Some(&b'%') => {
                    if let Some(start) = self.macro_starts.pop_back() {
                        self.close(AtomKind::Macro, start, base + i + 2);
                        i += 1;
                    }
                    i += 1;
                }
                b'|' if self.cells && bytes[i + 1..].starts_with(b">>") => {
                    self.cell_starts.push_back(base + i + 1);
                    i += 3;
                }
                b'<' if self.in_cell() && bytes[i..].starts_with(b"<<|") => {
                    if let Some(start) = self.cell_starts.pop_back() {
                        self.close(AtomKind::Cell, start, base + i + 2);
                    }
                    i += 2;
                }
                b'<' if bytes[i..].starts_with(b"<!--") => {
                    self.opaque = Some(Opaque {
                        kind: AtomKind::Html,
                        start: base + i,
                        name: b"",
                    });
                    i += 4;
                }
                b'<' => {
                    let Some(tag) = parse_tag(bytes, i) else {
                        i += 1;
                        continue;
                    };
                    let raw = RAW_ELEMENTS
                        .iter()
                        .find(|(name, _)| tag.is(name) && !tag.closing && !tag.self_closing);
                    match raw {
                        Some(&(name, kind)) => {
                            self.opaque = Some(Opaque {
                                kind,
                                start: base + i,
                                name,
                            });
                        }
                        None => self.close(AtomKind::Tag, base + i, base + tag.end),
                    }
                    i = tag.end;
                }
                _ => i += 1,
            }
        }
    }
}

/// All atoms of a complete piece of text, ordered by start. Atoms inside a variable's
/// arguments or a multi-line cell are included. `cells` as in [`Scan::cells`].
pub(crate) fn scan_all(bytes: &[u8], base: usize, cells: bool) -> Vec<Atom> {
    let mut scan = Scan {
        cells,
        ..Scan::default()
    };
    scan.run(bytes, base);
    scan.finish(base + bytes.len());
    scan.atoms.sort_unstable_by_key(|a| a.start);
    scan.atoms
}

/// End of the variable name at `start`, or `start` if there is none.
pub(crate) fn macro_name_end(bytes: &[u8], start: usize) -> usize {
    if !bytes.get(start).is_some_and(u8::is_ascii_alphabetic) {
        return start;
    }
    bytes[start..]
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b':'))
        .map_or(bytes.len(), |n| start + n)
}

pub(crate) fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

pub(crate) enum Close {
    /// `[start, end)` of the closing tag.
    Found(usize, usize),
    /// No closing tag begins before this offset; one may, with more input, begin at or after.
    NotBefore(usize),
}

impl Close {
    pub fn found(self) -> Option<usize> {
        match self {
            Close::Found(_, end) => Some(end),
            Close::NotBefore(_) => None,
        }
    }
}

/// Find `</name>`, ignoring case and allowing whitespace before `>`.
pub(crate) fn find_close(bytes: &[u8], from: usize, name: &[u8]) -> Close {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &bytes[i + 1..];
        let head = rest.len().min(name.len() + 1);
        let matches_head = rest[..head]
            .iter()
            .zip(std::iter::once(&b'/').chain(name))
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if !matches_head {
            i += 1;
            continue;
        }
        let mut j = i + 1 + head;
        while j < bytes.len() && crate::sink::is_space(bytes[j]) {
            j += 1;
        }
        match bytes.get(j) {
            None => return Close::NotBefore(i),
            Some(b'>') if head == name.len() + 1 => return Close::Found(i, j + 1),
            Some(_) => i = j.max(i + 1),
        }
    }
    Close::NotBefore(bytes.len())
}

/// An HTML tag. Offsets are into the slice given to [`parse_tag`].
#[derive(Clone, Copy)]
pub(crate) struct Tag<'a> {
    pub name: &'a [u8],
    /// Everything between the name and `>` (or `/>`, for a self-closing tag).
    pub attrs: &'a [u8],
    pub closing: bool,
    pub self_closing: bool,
    pub end: usize,
}

impl Tag<'_> {
    pub fn is(&self, name: &[u8]) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }
}

/// Parse the tag at `bytes[start]`. TWiki requires both angle brackets on the same line, and
/// `<` or `>` in attribute values to be written as entities.
pub(crate) fn parse_tag(bytes: &[u8], start: usize) -> Option<Tag<'_>> {
    if bytes.get(start) != Some(&b'<') {
        return None;
    }
    let closing = bytes.get(start + 1) == Some(&b'/');
    let name_start = start + 1 + usize::from(closing);
    if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let len = bytes[name_start..]
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || b == b'-'))?;
    let name_end = name_start + len;
    if !matches!(bytes[name_end], b'>' | b'/' | b' ' | b'\t') {
        return None;
    }
    let close = name_end
        + bytes[name_end..]
            .iter()
            .position(|&b| matches!(b, b'>' | b'<' | b'\n'))?;
    if bytes[close] != b'>' {
        return None;
    }
    let self_closing = close > name_end && bytes[close - 1] == b'/';
    let mut attrs_end = close - usize::from(self_closing);
    if self_closing {
        while attrs_end > name_end && crate::sink::is_space(bytes[attrs_end - 1]) {
            attrs_end -= 1;
        }
    }
    Some(Tag {
        name: &bytes[name_start..name_end],
        attrs: &bytes[name_end..attrs_end],
        closing,
        self_closing,
        end: close + 1,
    })
}
