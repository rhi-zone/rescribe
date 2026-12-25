//! Lexical helpers shared by the scanner, the inline parser and the writer.

use std::borrow::Cow;

/// A window onto the input, addressed by absolute byte offset.
///
/// `StreamingParser` discards consumed input, so `base` is the offset of
/// `buf[0]` in the original document.
#[derive(Clone, Copy)]
pub(crate) struct Src<'a> {
    buf: &'a [u8],
    base: usize,
}

impl<'a> Src<'a> {
    pub fn new(buf: &'a [u8], base: usize) -> Self {
        Src { buf, base }
    }

    /// The byte at `i`, or 0 outside the window.
    #[inline]
    pub fn at(self, i: usize) -> u8 {
        i.checked_sub(self.base)
            .and_then(|i| self.buf.get(i))
            .copied()
            .unwrap_or(0)
    }

    pub fn bytes(self, a: usize, b: usize) -> &'a [u8] {
        self.buf.get(a - self.base..b - self.base).unwrap_or(&[])
    }

    /// Invalid UTF-8 becomes U+FFFD; every slice boundary is an ASCII byte, so
    /// decoding piecewise equals decoding the whole input.
    pub fn text(self, (a, b): (usize, usize)) -> Cow<'a, str> {
        String::from_utf8_lossy(self.bytes(a, b))
    }

    pub fn starts_with(self, i: usize, s: &[u8]) -> bool {
        s.iter().enumerate().all(|(k, &c)| self.at(i + k) == c)
    }

    pub fn find(self, needle: u8, a: usize, b: usize) -> Option<usize> {
        self.bytes(a, b)
            .iter()
            .position(|&c| c == needle)
            .map(|p| a + p)
    }

    pub fn skip_space(self, mut a: usize, b: usize) -> usize {
        while a < b && is_space(self.at(a)) {
            a += 1;
        }
        a
    }

    pub fn trim(self, a: usize, mut b: usize) -> (usize, usize) {
        let a = self.skip_space(a, b);
        while b > a && is_space(self.at(b - 1)) {
            b -= 1;
        }
        (a, b)
    }

    pub fn run(self, c: u8, a: usize, b: usize) -> usize {
        let mut i = a;
        while i < b && self.at(i) == c {
            i += 1;
        }
        i - a
    }
}

pub(crate) fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

// ── Tags ────────────────────────────────────────────────────────────────────

/// Extension tags: their content never reaches the wikitext parser.
/// `<ref>` is separate because its content is wikitext.
pub(crate) const EXTENSION_TAGS: &[&str] = &[
    "nowiki",
    "pre",
    "math",
    "chem",
    "ce",
    "syntaxhighlight",
    "source",
    "gallery",
    "poem",
    "score",
    "timeline",
    "hiero",
    "templatedata",
    "graph",
    "categorytree",
    "imagemap",
    "inputbox",
    "references",
    "section",
    "indicator",
    "templatestyles",
    "mapframe",
    "maplink",
    "charinsert",
];

pub(crate) const BLOCK_TAGS: &[&str] = &[
    "blockquote",
    "div",
    "center",
    "p",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "caption",
    "tr",
    "td",
    "th",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
];

pub(crate) const INLINE_TAGS: &[&str] = &[
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "strike",
    "del",
    "ins",
    "sub",
    "sup",
    "code",
    "tt",
    "kbd",
    "samp",
    "var",
    "big",
    "small",
    "span",
    "font",
    "cite",
    "dfn",
    "abbr",
    "q",
    "mark",
    "bdi",
    "bdo",
    "data",
    "time",
    "ruby",
    "rb",
    "rt",
    "rp",
    "rtc",
    "includeonly",
    "noinclude",
    "onlyinclude",
];

pub(crate) fn known(list: &[&'static str], name: &[u8]) -> Option<&'static str> {
    list.iter()
        .find(|t| t.as_bytes().eq_ignore_ascii_case(name))
        .copied()
}

pub(crate) struct Tag {
    pub name: (usize, usize),
    pub attrs: (usize, usize),
    pub closing: bool,
    pub self_closing: bool,
    pub end: usize,
}

/// Parse the tag starting at the `<` at `i`. A tag lies on one line and holds
/// no `<`, which bounds the scan to the distance to the next `<`.
pub(crate) fn tag_at(src: Src<'_>, i: usize, lim: usize) -> Option<Tag> {
    let mut j = i + 1;
    let closing = src.at(j) == b'/';
    if closing {
        j += 1;
    }
    let start = j;
    if j >= lim || !src.at(j).is_ascii_alphabetic() {
        return None;
    }
    while j < lim && src.at(j).is_ascii_alphanumeric() {
        j += 1;
    }
    let name = (start, j);
    if j >= lim || !(is_space(src.at(j)) || matches!(src.at(j), b'/' | b'>')) {
        return None;
    }
    while j < lim && src.at(j) != b'>' {
        if matches!(src.at(j), b'<' | b'\n') {
            return None;
        }
        j += 1;
    }
    if j >= lim {
        return None;
    }
    let self_closing = !closing && j > name.1 && src.at(j - 1) == b'/';
    Some(Tag {
        name,
        attrs: src.trim(name.1, j - usize::from(self_closing)),
        closing,
        self_closing,
        end: j + 1,
    })
}

// ── Attributes ──────────────────────────────────────────────────────────────

/// Byte ranges of an attribute: the whole `name=value` and the bare value.
type AttrRange = ((usize, usize), (usize, usize));

fn find_attr(attrs: &str, name: &str) -> Option<AttrRange> {
    let b = attrs.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (is_space(b[i]) || b[i] == b'=') {
            i += 1;
        }
        let start = i;
        while i < b.len() && !is_space(b[i]) && b[i] != b'=' {
            i += 1;
        }
        let key = (start, i);
        let mut j = i;
        while j < b.len() && is_space(b[j]) {
            j += 1;
        }
        let mut value = (i, i);
        if b.get(j) == Some(&b'=') {
            j += 1;
            while j < b.len() && is_space(b[j]) {
                j += 1;
            }
            match b.get(j) {
                Some(&q @ (b'"' | b'\'')) => {
                    let v = j + 1;
                    let e = b[v..].iter().position(|&c| c == q).map(|p| v + p);
                    value = (v, e.unwrap_or(b.len()));
                    i = e.map_or(b.len(), |e| e + 1);
                }
                _ => {
                    let v = j;
                    while j < b.len() && !is_space(b[j]) {
                        j += 1;
                    }
                    value = (v, j);
                    i = j;
                }
            }
        }
        if key.0 < key.1 && b[key.0..key.1].eq_ignore_ascii_case(name.as_bytes()) {
            return Some(((start, i), value));
        }
    }
    None
}

/// The value of attribute `name` in the raw attribute text of a tag, table,
/// row or cell, with character references decoded.
pub fn attribute(attrs: &str, name: &str) -> Option<String> {
    let (_, (a, b)) = find_attr(attrs, name)?;
    Some(decode(Cow::Borrowed(&attrs[a..b])).into_owned())
}

/// Split attribute `name` out of `attrs`, returning its value and the rest.
pub(crate) fn take_attr<'a>(
    attrs: Cow<'a, str>,
    name: &str,
) -> (Option<Cow<'a, str>>, Cow<'a, str>) {
    let Some(((s, e), (a, b))) = find_attr(&attrs, name) else {
        return (None, attrs);
    };
    let value = decode(Cow::Owned(attrs[a..b].to_string()));
    let (before, after) = (attrs[..s].trim_end(), attrs[e..].trim_start());
    let rest = match (before, after) {
        (x, "") | ("", x) => x.to_string(),
        (x, y) => format!("{x} {y}"),
    };
    (Some(value), Cow::Owned(rest))
}

// ── Character references ────────────────────────────────────────────────────

/// HTML 4 names for U+00A0 through U+00FF, in code point order.
const LATIN1: &[&str] = &[
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
    "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
    "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
    "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
    "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
    "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
    "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

/// The remaining HTML 4 names, the set MediaWiki's sanitizer accepts.
const NAMED: &[(&str, u32)] = &[
    ("amp", 0x26),
    ("lt", 0x3C),
    ("gt", 0x3E),
    ("quot", 0x22),
    ("OElig", 0x152),
    ("oelig", 0x153),
    ("Scaron", 0x160),
    ("scaron", 0x161),
    ("Yuml", 0x178),
    ("fnof", 0x192),
    ("circ", 0x2C6),
    ("tilde", 0x2DC),
    ("Alpha", 0x391),
    ("Beta", 0x392),
    ("Gamma", 0x393),
    ("Delta", 0x394),
    ("Epsilon", 0x395),
    ("Zeta", 0x396),
    ("Eta", 0x397),
    ("Theta", 0x398),
    ("Iota", 0x399),
    ("Kappa", 0x39A),
    ("Lambda", 0x39B),
    ("Mu", 0x39C),
    ("Nu", 0x39D),
    ("Xi", 0x39E),
    ("Omicron", 0x39F),
    ("Pi", 0x3A0),
    ("Rho", 0x3A1),
    ("Sigma", 0x3A3),
    ("Tau", 0x3A4),
    ("Upsilon", 0x3A5),
    ("Phi", 0x3A6),
    ("Chi", 0x3A7),
    ("Psi", 0x3A8),
    ("Omega", 0x3A9),
    ("alpha", 0x3B1),
    ("beta", 0x3B2),
    ("gamma", 0x3B3),
    ("delta", 0x3B4),
    ("epsilon", 0x3B5),
    ("zeta", 0x3B6),
    ("eta", 0x3B7),
    ("theta", 0x3B8),
    ("iota", 0x3B9),
    ("kappa", 0x3BA),
    ("lambda", 0x3BB),
    ("mu", 0x3BC),
    ("nu", 0x3BD),
    ("xi", 0x3BE),
    ("omicron", 0x3BF),
    ("pi", 0x3C0),
    ("rho", 0x3C1),
    ("sigmaf", 0x3C2),
    ("sigma", 0x3C3),
    ("tau", 0x3C4),
    ("upsilon", 0x3C5),
    ("phi", 0x3C6),
    ("chi", 0x3C7),
    ("psi", 0x3C8),
    ("omega", 0x3C9),
    ("thetasym", 0x3D1),
    ("upsih", 0x3D2),
    ("piv", 0x3D6),
    ("ensp", 0x2002),
    ("emsp", 0x2003),
    ("thinsp", 0x2009),
    ("zwnj", 0x200C),
    ("zwj", 0x200D),
    ("lrm", 0x200E),
    ("rlm", 0x200F),
    ("ndash", 0x2013),
    ("mdash", 0x2014),
    ("lsquo", 0x2018),
    ("rsquo", 0x2019),
    ("sbquo", 0x201A),
    ("ldquo", 0x201C),
    ("rdquo", 0x201D),
    ("bdquo", 0x201E),
    ("dagger", 0x2020),
    ("Dagger", 0x2021),
    ("bull", 0x2022),
    ("hellip", 0x2026),
    ("permil", 0x2030),
    ("prime", 0x2032),
    ("Prime", 0x2033),
    ("lsaquo", 0x2039),
    ("rsaquo", 0x203A),
    ("oline", 0x203E),
    ("frasl", 0x2044),
    ("euro", 0x20AC),
    ("image", 0x2111),
    ("weierp", 0x2118),
    ("real", 0x211C),
    ("trade", 0x2122),
    ("alefsym", 0x2135),
    ("larr", 0x2190),
    ("uarr", 0x2191),
    ("rarr", 0x2192),
    ("darr", 0x2193),
    ("harr", 0x2194),
    ("crarr", 0x21B5),
    ("lArr", 0x21D0),
    ("uArr", 0x21D1),
    ("rArr", 0x21D2),
    ("dArr", 0x21D3),
    ("hArr", 0x21D4),
    ("forall", 0x2200),
    ("part", 0x2202),
    ("exist", 0x2203),
    ("empty", 0x2205),
    ("nabla", 0x2207),
    ("isin", 0x2208),
    ("notin", 0x2209),
    ("ni", 0x220B),
    ("prod", 0x220F),
    ("sum", 0x2211),
    ("minus", 0x2212),
    ("lowast", 0x2217),
    ("radic", 0x221A),
    ("prop", 0x221D),
    ("infin", 0x221E),
    ("ang", 0x2220),
    ("and", 0x2227),
    ("or", 0x2228),
    ("cap", 0x2229),
    ("cup", 0x222A),
    ("int", 0x222B),
    ("there4", 0x2234),
    ("sim", 0x223C),
    ("cong", 0x2245),
    ("asymp", 0x2248),
    ("ne", 0x2260),
    ("equiv", 0x2261),
    ("le", 0x2264),
    ("ge", 0x2265),
    ("sub", 0x2282),
    ("sup", 0x2283),
    ("nsub", 0x2284),
    ("sube", 0x2286),
    ("supe", 0x2287),
    ("oplus", 0x2295),
    ("otimes", 0x2297),
    ("perp", 0x22A5),
    ("sdot", 0x22C5),
    ("lceil", 0x2308),
    ("rceil", 0x2309),
    ("lfloor", 0x230A),
    ("rfloor", 0x230B),
    ("lang", 0x2329),
    ("rang", 0x232A),
    ("loz", 0x25CA),
    ("spades", 0x2660),
    ("clubs", 0x2663),
    ("hearts", 0x2665),
    ("diams", 0x2666),
];

/// Decode the character reference starting at the `&` at `i`, returning the
/// offset after its `;` and the character.
pub(crate) fn entity_at(src: Src<'_>, i: usize, lim: usize) -> Option<(usize, char)> {
    let lim = lim.min(i + 12);
    let mut j = i + 1;
    let code = if src.at(j) == b'#' {
        j += 1;
        let radix = if matches!(src.at(j), b'x' | b'X') {
            j += 1;
            16
        } else {
            10
        };
        let start = j;
        let mut n: u32 = 0;
        while j < lim
            && let Some(d) = (src.at(j) as char).to_digit(radix)
        {
            n = n.saturating_mul(radix).saturating_add(d);
            j += 1;
        }
        if j == start || (n < 0x20 && !matches!(n, 9 | 10 | 13)) || (0x7F..0xA0).contains(&n) {
            return None;
        }
        n
    } else {
        let start = j;
        while j < lim && src.at(j).is_ascii_alphanumeric() {
            j += 1;
        }
        let name = src.bytes(start, j);
        let latin = LATIN1.iter().position(|n| n.as_bytes() == name);
        match latin {
            Some(p) => 0xA0 + p as u32,
            None => NAMED.iter().find(|(n, _)| n.as_bytes() == name)?.1,
        }
    };
    if j >= lim || src.at(j) != b';' {
        return None;
    }
    Some((j + 1, char::from_u32(code)?))
}

pub(crate) fn decode(s: Cow<'_, str>) -> Cow<'_, str> {
    if !s.contains('&') {
        return s;
    }
    let src = Src::new(s.as_bytes(), 0);
    let mut out = String::new();
    let (mut i, mut last) = (0, 0);
    while let Some(p) = src.find(b'&', i, s.len()) {
        if let Some((end, c)) = entity_at(src, p, s.len()) {
            out.push_str(&s[last..p]);
            out.push(c);
            i = end;
            last = end;
        } else {
            i = p + 1;
        }
    }
    if last == 0 {
        return s;
    }
    out.push_str(&s[last..]);
    Cow::Owned(out)
}

// ── URLs ────────────────────────────────────────────────────────────────────

const SCHEMES: &[&str] = &[
    "http://",
    "https://",
    "ftp://",
    "ftps://",
    "sftp://",
    "ssh://",
    "git://",
    "svn://",
    "irc://",
    "ircs://",
    "gopher://",
    "telnet://",
    "nntp://",
    "worldwind://",
    "mms://",
    "redis://",
    "mailto:",
    "news:",
    "urn:",
    "geo:",
    "magnet:",
    "bitcoin:",
    "matrix:",
    "sip:",
    "sips:",
    "sms:",
    "tel:",
    "xmpp:",
];

/// Length of the URL scheme at `i`, 0 if there is none.
pub(crate) fn scheme_len(src: Src<'_>, i: usize, lim: usize) -> usize {
    SCHEMES
        .iter()
        .find(|s| {
            i + s.len() <= lim
                && s.bytes()
                    .enumerate()
                    .all(|(k, c)| src.at(i + k).eq_ignore_ascii_case(&c))
        })
        .map_or(0, |s| s.len())
}

/// End of the run of URL characters from `i`. `|` ends a URL here, though
/// MediaWiki allows it, because it separates image parameters.
pub(crate) fn url_end(src: Src<'_>, mut i: usize, lim: usize) -> usize {
    while i < lim {
        let c = src.at(i);
        let stop = match c {
            0..=0x20 | 0x7F | b'<' | b'>' | b'"' | b'[' | b']' | b'|' => true,
            b'\'' => src.at(i + 1) == b'\'',
            b'{' => src.at(i + 1) == b'{',
            b'&' => src.starts_with(i, b"&lt;") || src.starts_with(i, b"&gt;"),
            0xC2 => src.at(i + 1) == 0xA0,
            0xE2 => {
                (src.at(i + 1) == 0x80 && matches!(src.at(i + 2), 0x80..=0x8A | 0xAF))
                    || (src.at(i + 1) == 0x81 && src.at(i + 2) == 0x9F)
            }
            0xE3 => src.at(i + 1) == 0x80 && src.at(i + 2) == 0x80,
            _ => false,
        };
        if stop {
            break;
        }
        i += 1;
    }
    i
}

/// The free-standing URL whose scheme's `:` is at `colon`, looking back no
/// further than `from`.
pub(crate) fn bare_url(
    src: Src<'_>,
    colon: usize,
    from: usize,
    lim: usize,
) -> Option<(usize, usize)> {
    let mut start = colon;
    while start > from && colon - start < 12 && src.at(start - 1).is_ascii_alphabetic() {
        start -= 1;
    }
    let before = if start > 0 { src.at(start - 1) } else { 0 };
    if start == colon || before.is_ascii_alphanumeric() || before == b'_' || before >= 0x80 {
        return None;
    }
    let scheme = scheme_len(src, start, lim);
    if scheme == 0 || start + scheme <= colon {
        return None;
    }
    let end = trim_url(src, start, url_end(src, start + scheme, lim));
    (end > start + scheme).then_some((start, end))
}

/// Punctuation ending a sentence is not part of a free-standing URL.
pub(crate) fn trim_url(src: Src<'_>, start: usize, mut end: usize) -> usize {
    let paren = src.find(b'(', start, end).is_some();
    while end > start {
        let c = src.at(end - 1);
        let trailing =
            matches!(c, b',' | b'.' | b':' | b'!' | b'?' | b';') || (c == b')' && !paren);
        if !trailing {
            break;
        }
        if c == b';' {
            let from = end.saturating_sub(12).max(start);
            let is_entity = (from..end)
                .rev()
                .find(|&k| src.at(k) == b'&')
                .and_then(|k| entity_at(src, k, end))
                .is_some_and(|(e, _)| e == end);
            if is_entity {
                break;
            }
        }
        end -= 1;
    }
    end
}

// ── Behavior switches ───────────────────────────────────────────────────────

const MAGIC_WORDS: &[&str] = &[
    "TOC",
    "NOTOC",
    "FORCETOC",
    "NOEDITSECTION",
    "NEWSECTIONLINK",
    "NONEWSECTIONLINK",
    "NOGALLERY",
    "HIDDENCAT",
    "EXPECTUNUSEDCATEGORY",
    "EXPECTUNUSEDTEMPLATE",
    "NOCONTENTCONVERT",
    "NOCC",
    "NOTITLECONVERT",
    "NOTC",
    "START",
    "END",
    "INDEX",
    "NOINDEX",
    "STATICREDIRECT",
    "NOGLOBAL",
    "DISAMBIG",
    "NOTALK",
    "ARCHIVEDTALK",
];

/// End of the behavior switch (`__TOC__`) starting at `i`.
pub(crate) fn magic_word(src: Src<'_>, i: usize, lim: usize) -> Option<usize> {
    if !src.starts_with(i, b"__") {
        return None;
    }
    let start = i + 2;
    let mut j = start;
    while j < lim && j - start < 24 && src.at(j).is_ascii_alphabetic() {
        j += 1;
    }
    (j + 2 <= lim && src.starts_with(j, b"__") && known(MAGIC_WORDS, src.bytes(start, j)).is_some())
        .then_some(j + 2)
}

// ── Images ──────────────────────────────────────────────────────────────────

/// The offset of the `:` if `target` names a file.
pub(crate) fn image_name(src: Src<'_>, target: (usize, usize)) -> Option<usize> {
    let colon = src.find(b':', target.0, target.1)?;
    let (a, b) = src.trim(target.0, colon);
    let name = src.bytes(a, b);
    (name.eq_ignore_ascii_case(b"file") || name.eq_ignore_ascii_case(b"image")).then_some(colon)
}

/// Whether `s` is an image parameter other than a caption, per
/// <https://www.mediawiki.org/wiki/Help:Images>.
pub(crate) fn is_image_option(s: &str) -> bool {
    const WORDS: &[&str] = &[
        "thumb",
        "thumbnail",
        "frame",
        "framed",
        "frameless",
        "border",
        "left",
        "right",
        "center",
        "centre",
        "none",
        "baseline",
        "sub",
        "super",
        "top",
        "text-top",
        "middle",
        "bottom",
        "text-bottom",
        "upright",
    ];
    const KEYS: &[&str] = &[
        "alt",
        "link",
        "page",
        "class",
        "lang",
        "upright",
        "thumb",
        "thumbnail",
        "start",
        "end",
        "thumbtime",
        "loop",
        "muted",
    ];
    let s = s.trim();
    if WORDS.contains(&s) {
        return true;
    }
    if let Some((key, _)) = s.split_once('=')
        && KEYS.contains(&key.trim_end())
    {
        return true;
    }
    s.strip_suffix("px").is_some_and(|n| {
        let n = n.trim_end();
        n.bytes().any(|c| c.is_ascii_digit())
            && n.bytes().all(|c| c.is_ascii_digit() || c == b'x')
            && n.bytes().filter(|&c| c == b'x').count() <= 1
    })
}
