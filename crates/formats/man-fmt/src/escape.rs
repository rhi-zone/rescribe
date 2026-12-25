//! Escape sequences: their extent and what they print. See groff(7).

use std::borrow::Cow;
use std::ops::Range;

/// Escapes nested deeper than this in the arguments of others are taken to have
/// none themselves. It bounds the recursion.
const MAX_NESTING: u8 = 16;

/// After this many unterminated escapes in a line, others that need a closing
/// delimiter aren't looked at, since each takes a search to the end of the line.
const MAX_UNTERMINATED: u8 = 64;

/// What an escape sequence does.
#[derive(Debug, PartialEq)]
pub(crate) enum Kind<'a> {
    /// Prints the text, which is empty if there's no Unicode equivalent.
    Print(Cow<'a, str>),
    /// Like `Print("")`, and there's something wrong with the sequence.
    Unknown(&'static str),
    Font(&'a str),
    Up,
    Down,
    /// `\c`
    Join,
    /// `\"`: the rest of the line is a comment.
    Comment,
}

/// What follows the letter of an escape sequence.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Nothing,
    /// Two characters.
    Two,
    /// Up to `]`.
    Bracketed,
    /// `X`, `(XX` or `[XXX]`
    Name,
    /// The same after an optional sign.
    SignedName,
    Size,
    /// Up to the next occurrence of the first character.
    Delimited,
}

impl Shape {
    fn of(letter: char) -> Self {
        match letter {
            '(' => Self::Two,
            '[' => Self::Bracketed,
            'f' | '*' | 'F' | 'g' | 'k' | 'm' | 'M' | 'O' | 'V' | 'Y' | '$' => Self::Name,
            'n' => Self::SignedName,
            's' => Self::Size,
            'A' | 'b' | 'B' | 'C' | 'D' | 'h' | 'H' | 'l' | 'L' | 'N' | 'o' | 'R' | 'S' | 'v'
            | 'w' | 'x' | 'X' | 'Z' => Self::Delimited,
            _ => Self::Nothing,
        }
    }

    /// The end of the sequence whose letter ends at `from`, and its argument.
    fn argument(self, s: &str, from: usize, depth: u8) -> Option<(usize, Range<usize>)> {
        match self {
            Self::Nothing => Some((from, from..from)),
            Self::Two => {
                let end = nth_char(s, from, 2)?;
                Some((end, from..end))
            }
            Self::Bracketed => {
                let close = closing(s, from, ']', depth)?;
                Some((close + 1, from..close))
            }
            Self::Name => match s[from..].chars().next()? {
                '(' => Self::Two.argument(s, from + 1, depth),
                '[' => Self::Bracketed.argument(s, from + 1, depth),
                _ => {
                    let end = nth_char(s, from, 1)?;
                    Some((end, from..end))
                }
            },
            Self::SignedName => {
                let signed = s[from..].starts_with(['+', '-']);
                Self::Name.argument(s, from + usize::from(signed), depth)
            }
            Self::Size => {
                let end = size(s, from, depth)?;
                Some((end, from..end))
            }
            Self::Delimited => {
                let delimiter = s[from..].chars().next()?;
                let open = from + delimiter.len_utf8();
                let close = closing(s, open, delimiter, depth)?;
                Some((close + delimiter.len_utf8(), open..close))
            }
        }
    }
}

/// Find `close`, passing over whole escape sequences.
fn closing(s: &str, from: usize, close: char, depth: u8) -> Option<usize> {
    let mut i = from;
    loop {
        let c = s[i..].chars().next()?;
        if c == close {
            return Some(i);
        }
        i += c.len_utf8();
        if c == '\\' {
            let at = letter(s, i);
            let c = s[at..].chars().next()?;
            i = at + c.len_utf8();
            if depth < MAX_NESTING {
                i = Shape::of(c).argument(s, i, depth + 1)?.0;
            }
        }
    }
}

/// Where the letter is of an escape sequence with `from` after the backslash.
/// `\E` is a backslash that isn't interpreted while a macro is being defined.
fn letter(s: &str, from: usize) -> usize {
    s.len() - s[from..].trim_start_matches('E').len()
}

/// The number of unterminated escapes in a line so far.
#[derive(Default)]
pub(crate) struct Unterminated(u8);

/// Read the escape sequence at `s[start..]`, which begins with a backslash.
/// Returns its end and meaning, or `None` if it's cut off by the end of `s`.
pub(crate) fn read<'a>(
    s: &'a str,
    start: usize,
    unterminated: &mut Unterminated,
) -> Option<(usize, Kind<'a>)> {
    read_nested(s, start, unterminated, 0)
}

fn read_nested<'a>(
    s: &'a str,
    start: usize,
    unterminated: &mut Unterminated,
    depth: u8,
) -> Option<(usize, Kind<'a>)> {
    let at = letter(s, start + 1);
    let c = s[at..].chars().next()?;
    let end = at + c.len_utf8();
    let shape = Shape::of(c);
    if shape != Shape::Nothing && unterminated.0 >= MAX_UNTERMINATED {
        return None;
    }
    let Some((end, argument)) = shape.argument(s, end, depth) else {
        unterminated.0 += 1;
        return None;
    };
    let argument = &s[argument];
    let print = |text: &'static str| Some((end, Kind::Print(Cow::Borrowed(text))));
    match c {
        '-' => print("-"),
        '\\' | 'e' => print("\\"),
        '.' => print("."),
        '_' => print("_"),
        '\'' => print("\u{b4}"),
        '`' => print("`"),
        ' ' | '~' => print("\u{a0}"),
        '0' => print("\u{2007}"),
        '|' => print("\u{2006}"),
        '^' => print("\u{200a}"),
        't' => print("\t"),
        '&' | ')' | '/' | ',' | '%' | ':' | 'a' | 'p' | 'r' | 'z' | '{' | '}' | '!' | '?'
        | '\n' => print(""),
        '\r' if s[end..].starts_with('\n') => Some((end + 1, Kind::Print("".into()))),
        '#' => {
            let newline = s[end..].find('\n').map(|i| end + i + 1);
            Some(newline.map_or((end, Kind::Comment), |e| (e, Kind::Print("".into()))))
        }
        '"' if at == start + 1 => Some((end, Kind::Comment)),
        '"' => None,
        'c' => Some((end, Kind::Join)),
        'u' => Some((end, Kind::Up)),
        'd' => Some((end, Kind::Down)),
        '(' | '[' | 'C' => Some((end, character(argument))),
        'f' => Some((end, Kind::Font(argument))),
        '*' => Some((end, string(argument))),
        'N' => {
            let c = argument.parse().ok().and_then(char::from_u32);
            Some((
                end,
                c.map_or(Kind::Unknown("invalid character number"), |c| {
                    Kind::Print(c.to_string().into())
                }),
            ))
        }
        'o' | 'Z' | 'b' => Some((
            end,
            Kind::Print(if argument.contains('\\') {
                decode_nested(argument, depth + 1).into()
            } else {
                argument.into()
            }),
        )),
        _ if shape != Shape::Nothing => Some((end, Kind::Print("".into()))),
        // troff prints the character after the backslash.
        _ => Some((end, Kind::Print(s[at..end].into()))),
    }
}

/// Whether an escape that prints nothing still does something visible.
/// `source` is the whole sequence.
pub(crate) fn has_effect(source: &str) -> bool {
    !matches!(
        source.as_bytes().get(letter(source, 1.min(source.len()))),
        None | Some(b'&' | b')' | b'/' | b',' | b'%' | b':' | b'\n' | b'\r' | b'#')
    )
}

/// The text a macro argument prints. Escapes that print nothing are dropped.
pub(crate) fn decode(s: &str) -> String {
    decode_nested(s, 0)
}

fn decode_nested(s: &str, depth: u8) -> String {
    if depth > MAX_NESTING {
        return String::new();
    }
    let mut out = String::with_capacity(s.len());
    let mut unterminated = Unterminated::default();
    let mut i = 0;
    while let Some(n) = s[i..].find('\\') {
        out.push_str(&s[i..i + n]);
        i += n;
        match read_nested(s, i, &mut unterminated, depth) {
            Some((end, kind)) => {
                match kind {
                    Kind::Print(text) => out.push_str(&text),
                    Kind::Unknown(_) => out.push_str(&s[i..end]),
                    _ => {}
                }
                i = end;
            }
            None => {
                out.push('\\');
                i += 1;
            }
        }
    }
    out.push_str(&s[i..]);
    out
}

fn nth_char(s: &str, from: usize, n: usize) -> Option<usize> {
    let mut chars = s[from..].chars();
    let mut end = from;
    for _ in 0..n {
        let c = chars.next().filter(|&c| c != '\n')?;
        end += c.len_utf8();
    }
    Some(end)
}

/// `N`, `±N`, `(NN`, `±(NN`, `(±NN`, `[±N]`, `±[N]`, `'±N'` or `±'N'`. The bare form takes a second
/// digit only if the first is 1, 2 or 3 and there's no sign.
fn size(s: &str, from: usize, depth: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let sign = |i: usize| usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
    let signed = sign(from);
    let i = from + signed;
    match bytes.get(i)? {
        b'(' => nth_char(s, i + 1 + sign(i + 1), 2),
        b'[' => closing(s, i + 1, ']', depth).map(|e| e + 1),
        b'\'' => closing(s, i + 1, '\'', depth).map(|e| e + 1),
        b'1'..=b'3' if signed == 0 && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
            Some(i + 2)
        }
        _ => nth_char(s, i, 1),
    }
}

/// The strings groff_man(7) and pod2man predefine.
fn string(name: &str) -> Kind<'static> {
    Kind::Print(Cow::Borrowed(match name {
        "R" => "\u{ae}",
        "Tm" => "\u{2122}",
        "lq" | "L\"" => "\u{201c}",
        "rq" | "R\"" => "\u{201d}",
        "Aq" => "'",
        "--" => "\u{2014}",
        "S" | "C`" | "C'" => "",
        _ => return Kind::Unknown("undefined string"),
    }))
}

fn character(name: &str) -> Kind<'static> {
    if let Some(text) = glyph(name) {
        return Kind::Print(Cow::Borrowed(text));
    }
    let text = if let Some((base, accents)) = name.split_once(' ') {
        composite(base, accents)
    } else {
        code_points(name)
    };
    text.map_or(Kind::Unknown("unknown special character"), |t| {
        Kind::Print(Cow::Owned(t))
    })
}

/// `u0041_0301` or `char65`
fn code_points(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix("char") {
        return char::from_u32(number.parse().ok()?).map(String::from);
    }
    name.strip_prefix('u')?
        .split('_')
        .map(|hex| {
            (hex.len() >= 4 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u32::from_str_radix(hex, 16).ok().and_then(char::from_u32))
                .flatten()
        })
        .collect()
}

/// `\[e aa]`: a base character and the names of the accents on it.
fn composite(base: &str, accents: &str) -> Option<String> {
    let mut text = match glyph(base) {
        Some(text) => text.to_string(),
        None if base.chars().count() == 1 => base.to_string(),
        None => code_points(base)?,
    };
    // The names in groff's composite.tmac, but not `"`: in `\[a "]` it starts a
    // quoted argument.
    for accent in accents.split(' ').filter(|a| !a.is_empty()) {
        text.push(match accent {
            "ga" | "`" => '\u{300}',
            "aa" | "'" => '\u{301}',
            "a^" | "ha" | "^" => '\u{302}',
            "a~" | "ti" | "~" => '\u{303}',
            "a-" | "-" => '\u{304}',
            "ab" => '\u{306}',
            "a." | "." => '\u{307}',
            "ad" | ":" => '\u{308}',
            "ao" => '\u{30a}',
            "a\"" => '\u{30b}',
            "ah" => '\u{30c}',
            "ac" | "," => '\u{327}',
            "ho" => '\u{328}',
            _ => return None,
        });
    }
    Some(text)
}

/// Text of the special character `\[name]`, from groff_char(7).
fn glyph(name: &str) -> Option<&'static str> {
    Some(match name {
        // The Bell System logo, which groff leaves out.
        "bs" => "",
        "radicalex" | "sqrtex" => "\u{203e}",
        "dq" => "\u{22}",
        "sh" => "\u{23}",
        "Do" => "\u{24}",
        "aq" => "\u{27}",
        "sl" => "\u{2f}",
        "at" => "\u{40}",
        "lB" => "\u{5b}",
        "rs" => "\u{5c}",
        "rB" => "\u{5d}",
        "ha" => "\u{5e}",
        "lC" => "\u{7b}",
        "ba" => "\u{7c}",
        "or" => "\u{7c}",
        "rC" => "\u{7d}",
        "ti" => "\u{7e}",
        "-D" => "\u{d0}",
        "Sd" => "\u{f0}",
        "TP" => "\u{de}",
        "Tp" => "\u{fe}",
        "ss" => "\u{df}",
        ".i" => "\u{131}",
        ".j" => "\u{237}",
        "Fn" => "\u{192}",
        "/L" => "\u{141}",
        "/l" => "\u{142}",
        "/O" => "\u{d8}",
        "/o" => "\u{f8}",
        "ff" => "\u{fb00}",
        "fi" => "\u{fb01}",
        "fl" => "\u{fb02}",
        "Fi" => "\u{fb03}",
        "Fl" => "\u{fb04}",
        "AE" => "\u{c6}",
        "ae" => "\u{e6}",
        "OE" => "\u{152}",
        "oe" => "\u{153}",
        "IJ" => "\u{132}",
        "ij" => "\u{133}",
        "a\"" => "\u{2dd}",
        "a-" => "\u{af}",
        "a." => "\u{2d9}",
        "a^" => "\u{5e}",
        "aa" => "\u{b4}",
        "ga" => "\u{60}",
        "ab" => "\u{2d8}",
        "ac" => "\u{b8}",
        "ad" => "\u{a8}",
        "ah" => "\u{2c7}",
        "ao" => "\u{2da}",
        "a~" => "\u{7e}",
        "ho" => "\u{2db}",
        "'A" => "\u{c1}",
        "'C" => "\u{106}",
        "'E" => "\u{c9}",
        "'I" => "\u{cd}",
        "'O" => "\u{d3}",
        "'U" => "\u{da}",
        "'Y" => "\u{dd}",
        "'a" => "\u{e1}",
        "'c" => "\u{107}",
        "'e" => "\u{e9}",
        "'i" => "\u{ed}",
        "'o" => "\u{f3}",
        "'u" => "\u{fa}",
        "'y" => "\u{fd}",
        ":A" => "\u{c4}",
        ":E" => "\u{cb}",
        ":I" => "\u{cf}",
        ":O" => "\u{d6}",
        ":U" => "\u{dc}",
        ":Y" => "\u{178}",
        ":a" => "\u{e4}",
        ":e" => "\u{eb}",
        ":i" => "\u{ef}",
        ":o" => "\u{f6}",
        ":u" => "\u{fc}",
        ":y" => "\u{ff}",
        "^A" => "\u{c2}",
        "^E" => "\u{ca}",
        "^I" => "\u{ce}",
        "^O" => "\u{d4}",
        "^U" => "\u{db}",
        "^a" => "\u{e2}",
        "^e" => "\u{ea}",
        "^i" => "\u{ee}",
        "^o" => "\u{f4}",
        "^u" => "\u{fb}",
        "`A" => "\u{c0}",
        "`E" => "\u{c8}",
        "`I" => "\u{cc}",
        "`O" => "\u{d2}",
        "`U" => "\u{d9}",
        "`a" => "\u{e0}",
        "`e" => "\u{e8}",
        "`i" => "\u{ec}",
        "`o" => "\u{f2}",
        "`u" => "\u{f9}",
        "~A" => "\u{c3}",
        "~N" => "\u{d1}",
        "~O" => "\u{d5}",
        "~a" => "\u{e3}",
        "~n" => "\u{f1}",
        "~o" => "\u{f5}",
        "vS" => "\u{160}",
        "vs" => "\u{161}",
        "vZ" => "\u{17d}",
        "vz" => "\u{17e}",
        ",C" => "\u{c7}",
        ",c" => "\u{e7}",
        "oA" => "\u{c5}",
        "oa" => "\u{e5}",
        "Bq" => "\u{201e}",
        "bq" => "\u{201a}",
        "lq" => "\u{201c}",
        "rq" => "\u{201d}",
        "oq" => "\u{2018}",
        "cq" => "\u{2019}",
        "Fo" => "\u{ab}",
        "Fc" => "\u{bb}",
        "fo" => "\u{2039}",
        "fc" => "\u{203a}",
        "r!" => "\u{a1}",
        "r?" => "\u{bf}",
        "pc" => "\u{b7}",
        "em" => "\u{2014}",
        "en" => "\u{2013}",
        "hy" => "\u{2010}",
        "la" => "\u{27e8}",
        "ra" => "\u{27e9}",
        "bv" => "\u{23aa}",
        "braceex" => "\u{23aa}",
        "bracketlefttp" => "\u{23a1}",
        "bracketleftex" => "\u{23a2}",
        "bracketleftbt" => "\u{23a3}",
        "bracketrighttp" => "\u{23a4}",
        "bracketrightex" => "\u{23a5}",
        "bracketrightbt" => "\u{23a6}",
        "lt" => "\u{23a7}",
        "lk" => "\u{23a8}",
        "lb" => "\u{23a9}",
        "bracelefttp" => "\u{23a7}",
        "braceleftmid" => "\u{23a8}",
        "braceleftbt" => "\u{23a9}",
        "braceleftex" => "\u{23aa}",
        "rt" => "\u{23ab}",
        "rk" => "\u{23ac}",
        "rb" => "\u{23ad}",
        "bracerighttp" => "\u{23ab}",
        "bracerightmid" => "\u{23ac}",
        "bracerightbt" => "\u{23ad}",
        "bracerightex" => "\u{23aa}",
        "parenlefttp" => "\u{239b}",
        "parenleftex" => "\u{239c}",
        "parenleftbt" => "\u{239d}",
        "parenrighttp" => "\u{239e}",
        "parenrightex" => "\u{239f}",
        "parenrightbt" => "\u{23a0}",
        "<-" => "\u{2190}",
        "->" => "\u{2192}",
        "<>" => "\u{2194}",
        "da" => "\u{2193}",
        "ua" => "\u{2191}",
        "va" => "\u{2195}",
        "lA" => "\u{21d0}",
        "rA" => "\u{21d2}",
        "hA" => "\u{21d4}",
        "dA" => "\u{21d3}",
        "uA" => "\u{21d1}",
        "vA" => "\u{21d5}",
        "an" => "\u{23af}",
        "br" => "\u{2502}",
        "ul" => "\u{5f}",
        "rn" => "\u{203e}",
        "ru" => "\u{5f}",
        "bb" => "\u{a6}",
        "ci" => "\u{25cb}",
        "bu" => "\u{2022}",
        "dg" => "\u{2020}",
        "dd" => "\u{2021}",
        "lz" => "\u{25ca}",
        "sq" => "\u{25a1}",
        "ps" => "\u{b6}",
        "sc" => "\u{a7}",
        "lh" => "\u{261c}",
        "rh" => "\u{261e}",
        "CR" => "\u{21b5}",
        "OK" => "\u{2713}",
        "co" => "\u{a9}",
        "rg" => "\u{ae}",
        "tm" => "\u{2122}",
        "ct" => "\u{a2}",
        "eu" => "\u{20ac}",
        "Eu" => "\u{20ac}",
        "Ye" => "\u{a5}",
        "Po" => "\u{a3}",
        "Cs" => "\u{a4}",
        "de" => "\u{b0}",
        "%0" => "\u{2030}",
        "fm" => "\u{2032}",
        "sd" => "\u{2033}",
        "mc" => "\u{b5}",
        "Of" => "\u{aa}",
        "Om" => "\u{ba}",
        "AN" => "\u{2227}",
        "OR" => "\u{2228}",
        "no" => "\u{ac}",
        "tno" => "\u{ac}",
        "te" => "\u{2203}",
        "fa" => "\u{2200}",
        "st" => "\u{220b}",
        "3d" => "\u{2234}",
        "tf" => "\u{2234}",
        "12" => "\u{bd}",
        "14" => "\u{bc}",
        "34" => "\u{be}",
        "18" => "\u{215b}",
        "38" => "\u{215c}",
        "58" => "\u{215d}",
        "78" => "\u{215e}",
        "S1" => "\u{b9}",
        "S2" => "\u{b2}",
        "S3" => "\u{b3}",
        "pl" => "\u{2b}",
        "-" => "\u{2d}",
        "mi" => "\u{2212}",
        "-+" => "\u{2213}",
        "+-" => "\u{b1}",
        "t+-" => "\u{b1}",
        "md" => "\u{22c5}",
        "mu" => "\u{d7}",
        "tmu" => "\u{d7}",
        "c*" => "\u{2297}",
        "c+" => "\u{2295}",
        "di" => "\u{f7}",
        "tdi" => "\u{f7}",
        "f/" => "\u{2044}",
        "**" => "\u{2217}",
        "<=" => "\u{2264}",
        ">=" => "\u{2265}",
        "<<" => "\u{226a}",
        ">>" => "\u{226b}",
        "eq" => "\u{3d}",
        "!=" => "\u{2260}",
        "==" => "\u{2261}",
        "ne" => "\u{2262}",
        "=~" => "\u{2245}",
        "|=" => "\u{2243}",
        "ap" => "\u{223c}",
        "~~" => "\u{2248}",
        "~=" => "\u{2248}",
        "pt" => "\u{221d}",
        "es" => "\u{2205}",
        "mo" => "\u{2208}",
        "nm" => "\u{2209}",
        "sb" => "\u{2282}",
        "nb" => "\u{2284}",
        "sp" => "\u{2283}",
        "nc" => "\u{2285}",
        "ib" => "\u{2286}",
        "ip" => "\u{2287}",
        "ca" => "\u{2229}",
        "cu" => "\u{222a}",
        "/_" => "\u{2220}",
        "pp" => "\u{22a5}",
        "is" => "\u{222b}",
        "integral" => "\u{222b}",
        "sum" => "\u{2211}",
        "product" => "\u{220f}",
        "coproduct" => "\u{2210}",
        "gr" => "\u{2207}",
        "sr" => "\u{221a}",
        "sqrt" => "\u{221a}",
        "lc" => "\u{2308}",
        "rc" => "\u{2309}",
        "lf" => "\u{230a}",
        "rf" => "\u{230b}",
        "if" => "\u{221e}",
        "Ah" => "\u{2135}",
        "Im" => "\u{2111}",
        "Re" => "\u{211c}",
        "wp" => "\u{2118}",
        "pd" => "\u{2202}",
        "-h" => "\u{210f}",
        "hbar" => "\u{210f}",
        "*A" => "\u{391}",
        "*B" => "\u{392}",
        "*G" => "\u{393}",
        "*D" => "\u{394}",
        "*E" => "\u{395}",
        "*Z" => "\u{396}",
        "*Y" => "\u{397}",
        "*H" => "\u{398}",
        "*I" => "\u{399}",
        "*K" => "\u{39a}",
        "*L" => "\u{39b}",
        "*M" => "\u{39c}",
        "*N" => "\u{39d}",
        "*C" => "\u{39e}",
        "*O" => "\u{39f}",
        "*P" => "\u{3a0}",
        "*R" => "\u{3a1}",
        "*S" => "\u{3a3}",
        "*T" => "\u{3a4}",
        "*U" => "\u{3a5}",
        "*F" => "\u{3a6}",
        "*X" => "\u{3a7}",
        "*Q" => "\u{3a8}",
        "*W" => "\u{3a9}",
        "*a" => "\u{3b1}",
        "*b" => "\u{3b2}",
        "*g" => "\u{3b3}",
        "*d" => "\u{3b4}",
        "*e" => "\u{3b5}",
        "*z" => "\u{3b6}",
        "*y" => "\u{3b7}",
        "*h" => "\u{3b8}",
        "*i" => "\u{3b9}",
        "*k" => "\u{3ba}",
        "*l" => "\u{3bb}",
        "*m" => "\u{3bc}",
        "*n" => "\u{3bd}",
        "*c" => "\u{3be}",
        "*o" => "\u{3bf}",
        "*p" => "\u{3c0}",
        "*r" => "\u{3c1}",
        "*s" => "\u{3c3}",
        "*t" => "\u{3c4}",
        "*u" => "\u{3c5}",
        "*f" => "\u{3d5}",
        "*x" => "\u{3c7}",
        "*q" => "\u{3c8}",
        "*w" => "\u{3c9}",
        "+e" => "\u{3f5}",
        "+h" => "\u{3d1}",
        "+p" => "\u{3d6}",
        "+f" => "\u{3c6}",
        "ts" => "\u{3c2}",
        "CL" => "\u{2663}",
        "SP" => "\u{2660}",
        "HE" => "\u{2665}",
        "DI" => "\u{2666}",
        _ => return None,
    })
}
