//! Keeping from pulldown-cmark what it would hide or misread.
//!
//! pulldown-cmark reports `\[a\]`, `&#91;a&#93;` and `[a]` as the same text, but
//! only the last is a MultiMarkdown reference. It takes `[#label]: word` for a
//! link definition, and doesn't know `\\[math\\]`. So before parsing, some pairs
//! of bytes are replaced by two-byte characters that the document doesn't
//! contain. They are punctuation, as is what they replace, so that emphasis next
//! to them is parsed the same. `\\[` becomes `$$` and a control character.
//! Offsets stay valid, and strings can be restored exactly.

use std::borrow::Cow;

#[cfg(feature = "reader-streaming")]
use commonmark_fmt::events::Event as CmEvent;

#[cfg(feature = "reader-streaming")]
use crate::options::LinkKind;

/// Two-byte characters that pulldown-cmark considers punctuation. There are as
/// many as pairs that can be masked, and one to spare.
const STAND_INS: [char; 24] = [
    '\u{70d}', '\u{70c}', '\u{70b}', '\u{70a}', '\u{709}', '\u{708}', '\u{707}', '\u{706}',
    '\u{705}', '\u{704}', '\u{703}', '\u{702}', '\u{701}', '\u{700}', '\u{66d}', '\u{66a}',
    '\u{60a}', '\u{609}', '\u{55f}', '\u{55e}', '\u{55d}', '\u{55c}', '\u{55b}', '\u{55a}',
];

/// Longer runs of digits or letters aren't entities that matter here.
const MAX_ENTITY: usize = 10;

/// In the order of [`Mask::math`].
const MATH: [&str; 4] = [r"\\[", r"\\]", r"\\(", r"\\)"];

/// Which characters stand in for what.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mask {
    /// The source of each of [`STAND_INS`]:
    ///
    /// - a backslash and the character it escapes
    /// - `&` and the first character of an entity, whose rest follows
    /// - `[#`, `[?` or `[>`, and `]:`, of what may be a note definition
    /// - `~~` and `~>` of a CriticMarkup substitution, which is only text here
    pairs: [Option<[u8; 2]>; STAND_INS.len()],
    /// Control characters that follow `$$` for an opening one of [`MATH`], and
    /// precede it for a closing one.
    math: Option<[u8; 4]>,
}

/// The result of [`mask`].
pub(crate) struct Masked {
    pub text: Vec<u8>,
    pub mask: Mask,
    /// The document contains so many of the possible stand-ins that something is
    /// left as it is, and can be misread.
    #[cfg_attr(not(feature = "reader-ast"), allow(dead_code))]
    pub incomplete: bool,
}

#[derive(Default)]
struct Scan {
    pairs: Vec<usize>,
    /// Positions of delimiters, with indices into [`MATH`].
    math: Vec<(usize, usize)>,
}

/// Mask `input`. Returns `None` if there is nothing to mask.
pub(crate) fn mask(input: &[u8]) -> Option<Masked> {
    let Scan { pairs, math } = scan(input);
    if pairs.is_empty() && math.is_empty() {
        return None;
    }

    let mut used = Used::default();
    used.find(input);
    let mut text = input.to_vec();
    let mut mask = Mask::default();
    let mut incomplete = false;
    for at in pairs {
        let pair = [input[at], input[at + 1]];
        let index = mask
            .pairs
            .iter()
            .position(|&p| p == Some(pair))
            .or_else(|| (0..STAND_INS.len()).find(|&i| !used.wide[i] && mask.pairs[i].is_none()));
        match index {
            Some(i) => {
                mask.pairs[i] = Some(pair);
                STAND_INS[i].encode_utf8(&mut text[at..at + 2]);
            }
            None => incomplete = true,
        }
    }
    if !math.is_empty() {
        // Neither NUL, which parsers replace, nor whitespace.
        let mut free =
            (1..32u8).filter(|&c| !used.control[usize::from(c)] && !matches!(c, 0x09..=0x0d));
        let controls: [Option<u8>; 4] = std::array::from_fn(|_| free.next());
        if let [Some(a), Some(b), Some(c), Some(d)] = controls {
            let controls = [a, b, c, d];
            for (at, kind) in math {
                let control = controls[kind];
                let delimiter = if kind % 2 == 0 {
                    [b'$', b'$', control]
                } else {
                    [control, b'$', b'$']
                };
                text[at..at + 3].copy_from_slice(&delimiter);
            }
            mask.math = Some(controls);
        } else {
            incomplete = true;
        }
    }
    Some(Masked {
        text,
        mask,
        incomplete,
    })
}

/// Find what to mask, in one pass.
fn scan(input: &[u8]) -> Scan {
    let mut found = Scan::default();
    // Nothing but container markers precede this on the line.
    let mut line_start = true;
    // Where a definition's label may have started.
    let mut definition = None;
    // The last bracket that isn't escaped.
    let mut bracket = None;
    let mut math: Option<OpenMath> = None;
    // `{~~`, and the `~>` after it.
    let mut critic: Option<(usize, Vec<usize>)> = None;
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        let next = rest.get(1).copied().unwrap_or(0);
        let after_bracket = i > 0 && bracket == Some(i - 1);
        match input[i] {
            b'\n' => {
                line_start = true;
                definition = None;
                let blank = rest[1..]
                    .iter()
                    .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'>'))
                    .is_none_or(|&b| b == b'\n');
                if blank {
                    if let Some(math) = math.take() {
                        math.leave_as_text(&mut found);
                    }
                    critic = None;
                }
            }
            b' ' | b'\t' | b'>' | b'*' | b'+' | b'-' | b'.' | b')' | b':' | b'0'..=b'9' => {}
            b'\\' => {
                line_start = false;
                let third = rest.get(2).copied().unwrap_or(0);
                if next == b'\\' && matches!(third, b'[' | b']' | b'(' | b')') {
                    match (third, math.take()) {
                        (b'[' | b'(', open) => {
                            if let Some(open) = open {
                                open.leave_as_text(&mut found);
                            }
                            math = Some(OpenMath {
                                at: i,
                                close: if third == b'[' { b']' } else { b')' },
                                braces: 0,
                                valid: true,
                            });
                            i += 3;
                            continue;
                        }
                        (_, Some(open)) if open.close == third => {
                            let kind = if third == b']' { 0 } else { 2 };
                            if open.valid && open.braces == 0 && i > open.at + 3 {
                                found.math.push((open.at, kind));
                                found.math.push((i, kind + 1));
                            } else {
                                open.leave_as_text(&mut found);
                                if third == b']' {
                                    found.pairs.push(i + 1);
                                }
                            }
                            i += 3;
                            continue;
                        }
                        (_, open) => math = open,
                    }
                } else if matches!(next, b'[' | b']' | b'^' | b'~')
                    || after_bracket && matches!(next, b'#' | b'?' | b'>' | b'%')
                {
                    found.pairs.push(i);
                }
                if next != b'\n' {
                    i += 1;
                }
            }
            b'&' => {
                line_start = false;
                if let Some((c, _)) = entity(&rest[1..])
                    && (matches!(c, '[' | ']' | '^' | '~')
                        || after_bracket && matches!(c, '#' | '?' | '>' | '%'))
                {
                    found.pairs.push(i);
                }
            }
            b'[' => {
                definition = Some(i).filter(|_| line_start && matches!(next, b'#' | b'?' | b'>'));
                bracket = Some(i);
                line_start = false;
            }
            b']' => {
                line_start = false;
                if let Some(open) = definition.take()
                    && next == b':'
                {
                    found.pairs.push(open);
                    found.pairs.push(i);
                }
            }
            b'{' => {
                line_start = false;
                if let Some(math) = &mut math {
                    math.braces += 1;
                }
                if rest.starts_with(b"{~~") {
                    critic = Some((i + 1, Vec::new()));
                    i += 2;
                }
            }
            b'}' => {
                line_start = false;
                if let Some(math) = &mut math {
                    math.valid &= math.braces > 0;
                    math.braces = math.braces.saturating_sub(1);
                }
            }
            b'$' => {
                line_start = false;
                if let Some(math) = &mut math {
                    math.valid = false;
                }
            }
            b'~' => {
                line_start = false;
                if next == b'>' {
                    if let Some((_, dividers)) = &mut critic {
                        dividers.push(i);
                    }
                } else if rest.starts_with(b"~~}")
                    && let Some((open, dividers)) = critic.take()
                    && !dividers.is_empty()
                {
                    found.pairs.push(open);
                    found.pairs.extend(dividers);
                    found.pairs.push(i);
                    i += 1;
                }
            }
            _ => line_start = false,
        }
        i += 1;
    }
    if let Some(math) = math {
        math.leave_as_text(&mut found);
    }
    found
}

/// `\\[` or `\\(` that has yet to be closed.
struct OpenMath {
    at: usize,
    close: u8,
    braces: usize,
    /// The content is such that pulldown-cmark takes it as math between `$$`:
    /// it has no `$`, and its braces match.
    valid: bool,
}

impl OpenMath {
    /// Keep the bracket of `\\[` from starting a reference. In CommonMark this is
    /// a backslash and a bracket, which can start a link, but in MultiMarkdown
    /// it is one token.
    fn leave_as_text(self, found: &mut Scan) {
        if self.close == b']' {
            found.pairs.push(self.at + 1);
        }
    }
}

/// Which stand-ins the document contains, as characters or as entities.
#[derive(Default)]
struct Used {
    wide: [bool; STAND_INS.len()],
    control: [bool; 32],
}

impl Used {
    fn find(&mut self, input: &[u8]) {
        for (i, &b) in input.iter().enumerate() {
            match b {
                0..32 => self.control[usize::from(b)] = true,
                b'&' => {
                    if let Some((c, _)) = entity(&input[i + 1..]) {
                        self.mark(c);
                    }
                }
                0xd5..=0xdc => {
                    let pair = input
                        .get(i..i + 2)
                        .and_then(|p| std::str::from_utf8(p).ok());
                    if let Some(c) = pair.and_then(|p| p.chars().next()) {
                        self.mark(c);
                    }
                }
                _ => {}
            }
        }
    }

    fn mark(&mut self, c: char) {
        if let Some(control) = self.control.get_mut(c as usize) {
            *control = true;
        } else if let Some(i) = STAND_INS.iter().position(|&s| s == c) {
            self.wide[i] = true;
        }
    }
}

/// Resolve the entity whose `&` precedes `text`, if it is numeric or stands for a
/// character that matters here. Also returns its length.
fn entity(text: &[u8]) -> Option<(char, usize)> {
    let len = text.iter().take(MAX_ENTITY).position(|&b| b == b';')?;
    let name = std::str::from_utf8(&text[..len]).ok()?;
    let c = match name {
        "lsqb" | "lbrack" => '[',
        "rsqb" | "rbrack" => ']',
        "Hat" => '^',
        "num" => '#',
        "quest" => '?',
        "gt" | "GT" => '>',
        "percnt" => '%',
        _ => {
            let number = name.strip_prefix('#')?;
            let (digits, radix, max) = match number.strip_prefix(['x', 'X']) {
                Some(hex) => (hex, 16, 6),
                None => (number, 10, 7),
            };
            if digits.len() > max || !digits.chars().all(|c| c.is_digit(radix)) {
                return None;
            }
            char::from_u32(u32::from_str_radix(digits, radix).ok()?)?
        }
    };
    Some((c, len + 1))
}

impl Mask {
    fn pair(&self, c: char) -> Option<[u8; 2]> {
        let index = STAND_INS.iter().position(|&s| s == c)?;
        self.pairs[index]
    }

    /// The source of a masked character that is still special: the opening of a
    /// note definition, or the closing with its colon.
    pub fn bracket(&self, c: char) -> Option<&'static str> {
        match &self.pair(c)? {
            b"[#" => Some("[#"),
            b"[?" => Some("[?"),
            b"[>" => Some("[>"),
            b"]:" => Some("]:"),
            _ => None,
        }
    }

    fn math_kind(&self, c: char) -> Option<usize> {
        self.math?.iter().position(|&m| char::from(m) == c)
    }

    /// If `source` is the content of masked math, whether it is display math, and
    /// its content without the control characters.
    pub fn math<'t>(&self, source: &'t str) -> Option<(bool, &'t str)> {
        let mut chars = source.chars();
        let open = self.math_kind(chars.next()?)?;
        let close = self.math_kind(chars.next_back()?)?;
        (open % 2 == 0 && close == open + 1).then_some((open == 0, chars.as_str()))
    }

    /// Undo the masking of a string. `verbatim` says that it is source text, in
    /// which backslashes and entities are kept.
    pub fn restore<'a>(&self, text: Cow<'a, str>, verbatim: bool) -> Cow<'a, str> {
        let hidden = |c| self.pair(c).is_some() || self.math_kind(c).is_some();
        if !text.contains(hidden) {
            return text;
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_ref();
        while let Some(at) = rest.find(hidden) {
            out.push_str(&rest[..at]);
            let mut chars = rest[at..].chars();
            let c = chars.next().unwrap_or_default();
            rest = chars.as_str();
            if let Some(kind) = self.math_kind(c) {
                if kind % 2 == 0 {
                    let len = out.strip_suffix("$$").map_or(out.len(), str::len);
                    out.truncate(len);
                } else {
                    rest = rest.strip_prefix("$$").unwrap_or(rest);
                }
                out.push_str(&MATH[kind][usize::from(!verbatim)..]);
                continue;
            }
            match self.pair(c) {
                Some([b'\\', escaped]) if !verbatim => out.push(char::from(escaped)),
                Some([b'&', first]) if !verbatim => {
                    let mut name = vec![first];
                    name.extend(rest.bytes().take(MAX_ENTITY));
                    match entity(&name) {
                        Some((c, len)) => {
                            out.push(c);
                            rest = &rest[len - 1..];
                        }
                        None => out.extend(['&', char::from(first)]),
                    }
                }
                Some(pair) => out.extend(pair.map(char::from)),
                None => {}
            }
        }
        out.push_str(rest);
        Cow::Owned(out)
    }

    /// Undo the masking of every string in `event`.
    #[cfg(feature = "reader-streaming")]
    pub fn restore_event<'a>(&self, event: CmEvent<'a>) -> CmEvent<'a> {
        let f = |text, verbatim| self.restore(text, verbatim);
        let link = |url, title: Option<_>, kind: LinkKind<_>| {
            (
                f(url, kind == LinkKind::Autolink),
                title.map(|t| f(t, false)),
                kind.map(|l| f(l, true)),
            )
        };
        match event {
            CmEvent::StartLink { url, title, kind } => {
                let (url, title, kind) = link(url, title, kind);
                CmEvent::StartLink { url, title, kind }
            }
            CmEvent::StartImage { url, title, kind } => {
                let (url, title, kind) = link(url, title, kind);
                CmEvent::StartImage { url, title, kind }
            }
            CmEvent::LinkDef { label, url, title } => CmEvent::LinkDef {
                label: f(label, true),
                url: f(url, false),
                title: title.map(|t| f(t, false)),
            },
            CmEvent::FrontMatter { kind, content } => CmEvent::FrontMatter {
                kind,
                content: f(content, true),
            },
            CmEvent::StartFootnoteDefinition { label } => CmEvent::StartFootnoteDefinition {
                label: f(label, true),
            },
            CmEvent::FootnoteReference { label } => CmEvent::FootnoteReference {
                label: f(label, true),
            },
            CmEvent::CodeBlock {
                language,
                content,
                style,
            } => CmEvent::CodeBlock {
                language: language.map(|l| f(l, false)),
                content: f(content, true),
                style,
            },
            CmEvent::Text(text) => CmEvent::Text(f(text, false)),
            CmEvent::Code(text) => CmEvent::Code(f(text, true)),
            CmEvent::HtmlBlock(text) => CmEvent::HtmlBlock(f(text, true)),
            CmEvent::HtmlInline(text) => CmEvent::HtmlInline(f(text, true)),
            CmEvent::InlineMath(text) => CmEvent::InlineMath(f(text, true)),
            CmEvent::DisplayMath(text) => CmEvent::DisplayMath(f(text, true)),
            // None of these holds a string.
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restored(input: &str, verbatim: bool) -> String {
        let masked = mask(input.as_bytes()).unwrap();
        assert_eq!(masked.text.len(), input.len());
        assert!(!masked.incomplete);
        let text = String::from_utf8(masked.text).unwrap();
        assert_ne!(text, input);
        masked.mask.restore(text.into(), verbatim).into_owned()
    }

    #[test]
    fn restoring() {
        for (input, resolved) in [
            (r"\[ \] \^ \~", "[ ] ^ ~"),
            (r"[\#a] [\?b] [\>c] [\%d]", "[#a] [?b] [>c] [%d]"),
            ("&#91; &#x5D; &lsqb; &Hat;a", "[ ] [ ^a"),
            ("[&num;a] [&gt;b]", "[#a] [>b]"),
            ("[#a]: b", "[#a]: b"),
            (r"\\[ a^2 \\] \\({b}\\)", r"\[ a^2 \] \({b}\)"),
            ("{~~a~>b~~}", "{~~a~>b~~}"),
        ] {
            assert_eq!(restored(input, true), input);
            assert_eq!(restored(input, false), resolved);
        }
        let not_math = r"\\[ $a \\]";
        assert_eq!(restored(not_math, true), not_math);
    }

    #[test]
    fn nothing_to_mask() {
        for input in [
            "",
            "a [b][#c] [d]: e",
            r"\# \> \* \\",
            "&amp; &#1234567890; &; &",
            "{~~a~~}",
        ] {
            assert!(mask(input.as_bytes()).is_none(), "{input:?}");
        }
    }

    #[test]
    fn characters_in_use_are_not_stand_ins() {
        for used in ["\u{70d}", "&#x70d;", "&#1805;"] {
            let input = format!(r"{used} \[");
            let masked = mask(input.as_bytes()).unwrap();
            assert_eq!(masked.mask.pair('\u{70d}'), None);
        }
        let all: String = STAND_INS.iter().collect();
        assert!(mask(format!(r"{all} \[").as_bytes()).unwrap().incomplete);
    }
}
