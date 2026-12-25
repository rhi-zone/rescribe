//! Reading and writing the parts of RTF that are data rather than text: the
//! font, color and list tables, document information, field instructions and
//! pictures. All of it works on RTF source kept in the tree, which is ASCII.

use crate::ast::{Block, Color, Font, Inline, RtfDoc};
use crate::codepage;
use crate::format::Format;
use crate::lex::{Token, next_token, tokens};
use crate::props::{control, has_word, needs_delimiter, push_rtf};
use crate::sem_writer::escape_into;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

// ── Reading RTF fragments ─────────────────────────────────────────────────────

/// One element of a group's content.
enum Piece<'a> {
    /// A nested group, without its braces.
    Group(&'a str),
    Token(Token<'a>, &'a str),
}

fn pieces(content: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut depth = 0usize;
    let mut group_start = 0;
    while let Some((token, end)) = next_token(content.as_bytes(), pos, true) {
        match token {
            Token::Open => {
                if depth == 0 {
                    group_start = end;
                }
                depth += 1;
            }
            Token::Close if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(Piece::Group(&content[group_start..pos]));
                }
            }
            _ if depth == 0 => out.push(Piece::Token(token, &content[pos..end])),
            _ => {}
        }
        pos = end;
    }
    out
}

/// The content of a group given with its braces.
fn inner(group: &str) -> &str {
    let group = group.strip_prefix('{').unwrap_or(group);
    group.strip_suffix('}').unwrap_or(group)
}

/// The nested groups of `content`, with the name of each.
fn named_groups(content: &str) -> impl Iterator<Item = (&str, &str)> {
    pieces(content).into_iter().filter_map(|p| match p {
        Piece::Group(g) => Some((crate::words::group_name(g), g)),
        Piece::Token(..) => None,
    })
}

/// Text put together from characters, UTF-16 units and bytes in a code page.
struct TextBuf {
    codepage: u16,
    text: String,
    bytes: Vec<u8>,
    units: Vec<u16>,
    /// All bytes could be decoded.
    complete: bool,
}

impl TextBuf {
    fn flush(&mut self) {
        if !self.units.is_empty() {
            self.text.push_str(&String::from_utf16_lossy(&self.units));
            self.units.clear();
        }
        self.complete &= codepage::decode_all(self.codepage, &self.bytes, &mut self.text);
        self.bytes.clear();
    }

    fn bytes(&mut self, bytes: &[u8]) {
        if !self.units.is_empty() {
            self.flush();
        }
        self.bytes.extend_from_slice(bytes);
    }

    fn unit(&mut self, unit: u16) {
        if !self.bytes.is_empty() {
            self.flush();
        }
        self.units.push(unit);
    }

    fn char(&mut self, c: char) {
        self.flush();
        self.text.push(c);
    }
}

/// The text of a fragment, and whether all of it could be decoded; bytes that
/// could not are written out as `\'hh`. Control words other than characters are
/// skipped, as are `{\*…}` groups except where the fragment itself starts with
/// `\*`.
pub(crate) fn plain_text(rtf: &str, cp: u16) -> (String, bool) {
    let mut out = TextBuf {
        codepage: cp,
        text: String::new(),
        bytes: Vec::new(),
        units: Vec::new(),
        complete: true,
    };
    let mut fallback = vec![1usize];
    let mut skip = 0usize;
    let mut depth = 0usize;
    let mut hidden_from: Option<usize> = None;
    let mut after_open = false;
    for (token, _) in tokens(rtf.as_bytes()) {
        let opened = std::mem::replace(&mut after_open, false);
        match token {
            Token::Open => {
                depth += 1;
                after_open = true;
                skip = 0;
                fallback.push(*fallback.last().unwrap_or(&1));
                continue;
            }
            Token::Close => {
                if hidden_from == Some(depth) {
                    hidden_from = None;
                }
                depth = depth.saturating_sub(1);
                skip = 0;
                if fallback.len() > 1 {
                    fallback.pop();
                }
                continue;
            }
            Token::Symbol(b'*') if opened && hidden_from.is_none() => {
                hidden_from = Some(depth);
            }
            _ => {}
        }
        if hidden_from.is_some() {
            continue;
        }
        if let Token::Word { name: "u", param } = token {
            out.unit(param.unwrap_or(0) as u16);
            skip = *fallback.last().unwrap_or(&1);
            continue;
        }
        match token {
            Token::Text(t) => {
                let n = skip.min(t.len());
                skip -= n;
                out.bytes(&t[n..]);
            }
            Token::Hex(_) | Token::Symbol(_) if skip > 0 => skip -= 1,
            Token::Hex(b) => out.bytes(&[b]),
            Token::Symbol(s @ (b'\\' | b'{' | b'}')) => out.bytes(&[s]),
            Token::Symbol(b'~') => out.char('\u{A0}'),
            Token::Symbol(b'-') => out.char('\u{AD}'),
            Token::Symbol(b'_') => out.char('\u{2011}'),
            Token::Literal(s) => out.bytes(s.as_bytes()),
            Token::Word {
                name: "uc",
                param: Some(n),
            } => {
                if let Some(last) = fallback.last_mut() {
                    *last = usize::try_from(n).unwrap_or(0);
                }
            }
            Token::Word { name, .. } => {
                if let Some(c) = crate::words::special_char(name) {
                    out.char(c);
                }
            }
            _ => {}
        }
    }
    out.flush();
    (out.text, out.complete)
}

/// Whether `rtf` is a `{\nonesttables …}` group with nothing but the paragraph
/// end that keeps the cells of a nested table apart in old readers.
pub(crate) fn is_cell_separator(rtf: &str) -> bool {
    tokens(rtf.as_bytes()).all(|(token, _)| match token {
        Token::Open | Token::Close | Token::Newline => true,
        Token::Word { name, .. } => matches!(name, "nonesttables" | "par"),
        Token::Text(text) => text.iter().all(|b| *b == b' '),
        _ => false,
    })
}

// ── Font table ────────────────────────────────────────────────────────────────

/// Reads a `{\fonttbl …}` group. The flag tells whether an entry had to be
/// left out because it has no `\fN`.
pub(crate) fn parse_font_table(group: &str, cp: u16) -> (Vec<Font>, bool) {
    let mut fonts = Vec::new();
    let mut incomplete = false;
    let mut add = |entry: &str| match parse_font(entry, cp) {
        Some(font) => fonts.push(font),
        None => incomplete |= !entry.trim_matches([' ', ';']).is_empty(),
    };
    // Entries may stand in groups of their own or follow each other, ended by
    // semicolons.
    let mut loose = String::new();
    for piece in pieces(inner(group)) {
        match piece {
            Piece::Token(
                Token::Word {
                    name: "fonttbl", ..
                }
                | Token::Newline,
                _,
            ) => {}
            Piece::Group(entry) if loose.is_empty() => add(entry),
            Piece::Group(part) => {
                let _ = write!(loose, "{{{part}}}");
            }
            Piece::Token(Token::Text(_), text) => {
                for part in text.split_inclusive(';') {
                    push_rtf(&mut loose, part);
                    if part.ends_with(';') {
                        add(&loose);
                        loose.clear();
                    }
                }
                if loose.trim().is_empty() {
                    loose.clear();
                }
            }
            Piece::Token(_, raw) => push_rtf(&mut loose, raw),
        }
    }
    add(&loose);
    (fonts, incomplete)
}

fn parse_font(entry: &str, cp: u16) -> Option<Font> {
    let mut index = None;
    let mut props = String::new();
    let mut name = String::new();
    for piece in pieces(entry) {
        match piece {
            Piece::Token(Token::Word { name: "f", param }, _) => index = Some(param.unwrap_or(0)),
            Piece::Token(Token::Word { name: "u", .. }, raw) => push_rtf(&mut name, raw),
            Piece::Token(Token::Word { name: word, param }, _) => {
                props.push_str(&control(word, param));
            }
            Piece::Token(Token::Newline, _) => {}
            Piece::Token(_, raw) => push_rtf(&mut name, raw),
            Piece::Group(g) => {
                let _ = write!(props, "{{{g}}}");
            }
        }
    }
    let font_cp = font_codepage(&props).unwrap_or(cp);
    let source = name.trim();
    let source = source.strip_suffix(';').unwrap_or(source).trim_end();
    let (name, complete) = plain_text(source, font_cp);
    Some(Font {
        index: index?,
        name: name.trim().to_string(),
        raw_name: match complete {
            true => String::new(),
            false => source.to_string(),
        },
        props,
    })
}

/// The code page of text in a font with these properties, or `None` if it is
/// the document's.
pub(crate) fn font_codepage(props: &str) -> Option<u16> {
    word_param(props, "cpg", "")
        .and_then(|n| u16::try_from(n).ok())
        .filter(|cp| *cp != 0)
        .or_else(|| codepage::from_charset(word_param(props, "fcharset", "")?))
}

pub(crate) fn font_table_rtf(fonts: &[Font]) -> String {
    let mut out = String::new();
    if fonts.is_empty() {
        return out;
    }
    out.push_str("{\\fonttbl");
    for font in fonts {
        let _ = write!(out, "{{\\f{}{} ", font.index, font.props);
        match font.raw_name.is_empty() {
            true => escape_into(&mut out, &font.name),
            false => out.push_str(&font.raw_name),
        }
        out.push_str(";}");
    }
    out.push('}');
    out
}

/// The font number to write for a name.
pub(crate) struct FontIndex {
    pub(crate) by_name: HashMap<String, i32>,
}

impl FontIndex {
    pub(crate) fn new(fonts: &[Font]) -> Self {
        // A number declared twice means its last entry.
        let by_index: HashMap<i32, usize> = fonts
            .iter()
            .enumerate()
            .map(|(i, f)| (f.index, i))
            .collect();
        let mut by_name = HashMap::new();
        for (i, font) in fonts.iter().enumerate() {
            if by_index.get(&font.index) == Some(&i) {
                by_name.entry(font.name.clone()).or_insert(font.index);
            }
        }
        FontIndex { by_name }
    }
}

/// The font `\deffN` in the prolog selects.
pub(crate) fn default_font_index(prolog: &str) -> i32 {
    pieces(prolog)
        .iter()
        .find_map(|p| match p {
            Piece::Token(
                Token::Word {
                    name: "deff",
                    param,
                },
                _,
            ) => *param,
            _ => None,
        })
        .unwrap_or(0)
}

pub(crate) fn default_font_name(fonts: &[Font], prolog: &str) -> Option<String> {
    let index = default_font_index(prolog);
    fonts
        .iter()
        .rfind(|f| f.index == index)
        .map(|f| f.name.clone())
}

// ── Color table ───────────────────────────────────────────────────────────────

/// Reads a `{\colortbl …}` group. Content that is not a color definition stays
/// in the `props` of the entry it was found in.
pub(crate) fn parse_color_table(group: &str) -> Vec<Color> {
    let mut colors = Vec::new();
    let mut entry = Color::default();
    for piece in pieces(inner(group)) {
        match piece {
            Piece::Token(
                Token::Word {
                    name: "colortbl", ..
                }
                | Token::Newline,
                _,
            ) => {}
            Piece::Token(
                Token::Word {
                    name: name @ ("red" | "green" | "blue"),
                    param,
                },
                _,
            ) => {
                let value = param.unwrap_or(0).clamp(0, 255) as u8;
                let rgb = entry.rgb.get_or_insert((0, 0, 0));
                match name {
                    "red" => rgb.0 = value,
                    "green" => rgb.1 = value,
                    _ => rgb.2 = value,
                }
            }
            Piece::Token(Token::Text(_), text) => {
                for part in text.split_inclusive(';') {
                    let (part, ends) = match part.strip_suffix(';') {
                        Some(part) => (part, true),
                        None => (part, false),
                    };
                    if !part.trim().is_empty() {
                        push_rtf(&mut entry.props, part.trim_start());
                    }
                    if ends {
                        colors.push(std::mem::take(&mut entry));
                    }
                }
            }
            Piece::Token(_, raw) => push_rtf(&mut entry.props, raw.trim_end()),
            Piece::Group(g) => {
                let _ = write!(entry.props, "{{{g}}}");
            }
        }
    }
    if entry != Color::default() {
        colors.push(entry);
    }
    colors
}

pub(crate) fn color_table_rtf(colors: &[Color]) -> String {
    let mut out = String::new();
    if colors.is_empty() {
        return out;
    }
    out.push_str("{\\colortbl");
    for color in colors {
        if let Some((r, g, b)) = color.rgb {
            let _ = write!(out, "\\red{r}\\green{g}\\blue{b}");
        }
        push_rtf(&mut out, &color.props);
        out.push(';');
    }
    out.push('}');
    out
}

// ── Fonts and colors in use ───────────────────────────────────────────────────

/// The colors text in `doc` uses, in order of first use.
pub fn collect_used_colors(doc: &RtfDoc) -> Vec<(u8, u8, u8)> {
    let mut used = Vec::new();
    let mut seen = HashSet::new();
    visit_formats(&doc.blocks, &mut |format| {
        if let Format::Color(r, g, b) | Format::BgColor(r, g, b) = format
            && seen.insert((r, g, b))
        {
            used.push((r, g, b));
        }
    });
    used
}

/// The names of the fonts text in `doc` uses, in order of first use.
pub fn collect_used_fonts(doc: &RtfDoc) -> Vec<String> {
    let mut used = Vec::new();
    let mut seen = HashSet::new();
    visit_formats(&doc.blocks, &mut |format| {
        if let Format::Font(name) = format
            && seen.insert(name.clone())
        {
            used.push(name.to_string());
        }
    });
    used
}

fn visit_formats(blocks: &[Block], f: &mut dyn FnMut(Format)) {
    for block in blocks {
        match block {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                visit_inline_formats(inlines, f);
            }
            Block::List { items, .. } => items.iter().for_each(|item| visit_formats(item, f)),
            Block::Table { rows, .. } => rows
                .iter()
                .flat_map(|row| &row.cells)
                .for_each(|cell| visit_formats(&cell.blocks, f)),
            Block::Raw { .. } => {}
        }
    }
}

fn visit_inline_formats(inlines: &[Inline], f: &mut dyn FnMut(Format)) {
    for inline in inlines {
        if let Some((format, children)) = Format::of(inline) {
            f(format);
            visit_inline_formats(children, f);
            continue;
        }
        match inline {
            Inline::Link { children, .. } | Inline::Field { children, .. } => {
                visit_inline_formats(children, f);
            }
            Inline::Footnote {
                content: blocks, ..
            }
            | Inline::Shape { text: blocks, .. } => {
                visit_formats(blocks, f);
            }
            _ => {}
        }
    }
}

/// The document's tables with every font and color in use added.
pub(crate) fn complete(doc: &RtfDoc) -> (Vec<Font>, Vec<Color>) {
    let mut fonts = doc.font_table.clone();
    let mut declared: HashSet<String> = fonts.iter().map(|f| f.name.clone()).collect();
    for name in collect_used_fonts(doc) {
        if !declared.insert(name.clone()) {
            continue;
        }
        if fonts.is_empty() {
            fonts.push(Font {
                index: default_font_index(&doc.prolog),
                name: "Times New Roman".to_string(),
                props: "\\froman".to_string(),
                ..Font::default()
            });
        }
        let index = fonts.iter().map(|f| f.index).max().unwrap_or(0);
        fonts.push(Font {
            index: index.saturating_add(1),
            name,
            ..Font::default()
        });
    }

    let mut colors = doc.color_table.clone();
    let mut declared: HashSet<_> = colors.iter().filter_map(|c| c.rgb).collect();
    for rgb in collect_used_colors(doc) {
        if declared.insert(rgb) {
            if colors.is_empty() {
                colors.push(Color::default());
            }
            colors.push(Color::from(rgb));
        }
    }
    (fonts, colors)
}

// ── Lists ─────────────────────────────────────────────────────────────────────

/// What `\lsN` refers to, through the list override table and the list table.
#[derive(Default)]
pub(crate) struct ListTables {
    /// `\levelnfc` of each level, by `\listid`.
    lists: HashMap<i32, Vec<i32>>,
    /// `\listid` by `\ls`.
    overrides: HashMap<i32, i32>,
}

impl ListTables {
    pub(crate) fn read_lists(&mut self, group: &str) {
        for (_, list) in named_groups(inner(group)).filter(|(name, _)| *name == "list") {
            let mut id = 0;
            let mut levels = Vec::new();
            for piece in pieces(list) {
                match piece {
                    Piece::Token(
                        Token::Word {
                            name: "listid",
                            param,
                        },
                        _,
                    ) => id = param.unwrap_or(0),
                    Piece::Group(g) if crate::words::group_name(g) == "listlevel" => {
                        levels.push(word_param(g, "levelnfcn", "levelnfc").unwrap_or(0));
                    }
                    _ => {}
                }
            }
            self.lists.insert(id, levels);
        }
    }

    pub(crate) fn read_overrides(&mut self, group: &str) {
        for (_, entry) in named_groups(inner(group)).filter(|(n, _)| *n == "listoverride") {
            if let (Some(id), Some(ls)) =
                (word_param(entry, "listid", ""), word_param(entry, "ls", ""))
            {
                self.overrides.insert(ls, id);
            }
        }
    }

    /// Whether level `level` of list `ls` is numbered, if it is declared.
    pub(crate) fn is_ordered(&self, ls: i32, level: u8) -> Option<bool> {
        const NFC_BULLET: i32 = 23;
        const NFC_NONE: i32 = 255;
        self.overrides
            .get(&ls)
            .and_then(|id| self.lists.get(id))
            .and_then(|levels| levels.get(usize::from(level)))
            .map(|nfc| *nfc != NFC_BULLET && *nfc != NFC_NONE)
    }
}

/// The parameter of the first `first` word directly in `content`, else of the
/// first `second` word.
fn word_param(content: &str, first: &str, second: &str) -> Option<i32> {
    let pieces = pieces(content);
    let find = |wanted: &str| {
        pieces.iter().find_map(|p| match p {
            Piece::Token(Token::Word { name, param }, _) if *name == wanted => *param,
            _ => None,
        })
    };
    find(first).or_else(|| find(second))
}

/// How a `{\*\pn …}` group numbers its paragraph.
pub(crate) struct PnKind {
    pub(crate) ordered: bool,
    /// The paragraph belongs to the item before it.
    pub(crate) continues: bool,
    pub(crate) level: u8,
}

pub(crate) fn parse_pn(group: &str) -> Option<PnKind> {
    pieces(inner(group)).iter().find_map(|p| {
        let Piece::Token(Token::Word { name, param }, _) = p else {
            return None;
        };
        let (ordered, continues) = match *name {
            "pnlvlblt" => (false, false),
            "pnlvlbody" | "pnlvl" => (true, false),
            "pnlvlcont" => (false, true),
            _ => return None,
        };
        let level = match *name {
            "pnlvl" => param.unwrap_or(1).clamp(1, 9) as u8 - 1,
            _ => 0,
        };
        Some(PnKind {
            ordered,
            continues,
            level,
        })
    })
}

// ── Shapes ────────────────────────────────────────────────────────────────────

/// Name and value of a `{\sp{\sn name}{\sv value}}` group, or `None` if it
/// holds anything else.
pub(crate) fn parse_shape_property(group: &str) -> Option<(String, String)> {
    let mut name = None;
    let mut value = None;
    for piece in pieces(inner(group)) {
        match piece {
            Piece::Token(Token::Word { name: "sp", .. } | Token::Newline, _) => {}
            Piece::Group(g) => {
                let slot = match crate::words::group_name(g) {
                    "sn" => &mut name,
                    "sv" => &mut value,
                    _ => return None,
                };
                let content = after_word(g);
                if slot.replace(content.to_string()).is_some() {
                    return None;
                }
            }
            Piece::Token(..) => return None,
        }
    }
    Some((name?, value.unwrap_or_default()))
}

/// What follows the control word that starts `content`, and its delimiter.
pub(crate) fn after_word(content: &str) -> &str {
    let content = content.strip_prefix("\\*").unwrap_or(content);
    match next_token(content.as_bytes(), 0, true) {
        Some((Token::Word { .. }, end)) => &content[end..],
        _ => content,
    }
}

// ── Document information ──────────────────────────────────────────────────────

/// The fields of `{\info …}` that hold text.
#[rustfmt::skip]
pub(crate) const INFO_FIELDS: &[&str] = &[
    "title", "subject", "author", "manager", "company", "operator", "category", "keywords",
    "comment", "doccomm", "hlinkbase",
];

/// The text fields of the `{\info …}` groups in `prolog`, and whether all of
/// their text could be decoded.
pub(crate) fn parse_info(prolog: &str, cp: u16) -> (Vec<(String, String)>, bool) {
    let mut fields = Vec::new();
    let mut complete = true;
    let infos = named_groups(prolog).filter(|(name, _)| *name == "info");
    for (name, group) in infos.flat_map(|(_, info)| named_groups(info)) {
        let (name, group) = match name {
            // `{\upr{\title ANSI}{\*\ud{\title Unicode}}}`
            "upr" => {
                let ud = named_groups(group).find(|(name, _)| *name == "ud");
                let field = match ud {
                    Some((_, ud)) => named_groups(ud).next(),
                    None => named_groups(group).next(),
                };
                match field {
                    Some(field) => field,
                    None => continue,
                }
            }
            _ => (name, group),
        };
        if INFO_FIELDS.contains(&name) {
            let (text, is_complete) = plain_text(after_word(group), cp);
            fields.push((name.to_string(), text));
            complete &= is_complete;
        }
    }
    (fields, complete)
}

/// An `{\info …}` group with the given fields, or empty if there are none.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn info_rtf<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        let _ = write!(out, "{{\\{name} ");
        escape_into(&mut out, value);
        out.push('}');
    }
    match out.is_empty() {
        true => out,
        false => format!("{{\\info{out}}}"),
    }
}

/// The code page the prolog declares.
pub(crate) fn document_codepage(prolog: &str) -> u16 {
    let declared = pieces(prolog).into_iter().filter_map(|p| match p {
        Piece::Token(Token::Word { name, param }, _) => codepage::from_header_word(name, param),
        _ => None,
    });
    declared.last().unwrap_or(codepage::DEFAULT)
}

// ── Fields ────────────────────────────────────────────────────────────────────

/// The words of the instruction in `field` (see [`Inline::Field`]), if its
/// type is `kind`. Switches keep their backslash.
fn field_arguments(field: &str, kind: &str, cp: u16) -> Option<Vec<String>> {
    let (_, instruction) = named_groups(field).find(|(name, _)| *name == "fldinst")?;
    let (text, _) = plain_text(after_word(instruction), cp);
    let mut args = Vec::new();
    let mut chars = text.trim().chars().peekable();
    while let Some(c) = chars.next() {
        let mut arg = String::new();
        if c.is_whitespace() {
            continue;
        } else if c == '"' {
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => arg.push(chars.next().unwrap_or('\\')),
                    c => arg.push(c),
                }
            }
        } else {
            arg.push(c);
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                arg.push(c);
            }
        }
        args.push(arg);
    }
    let is_kind = args.first().is_some_and(|a| a.eq_ignore_ascii_case(kind));
    is_kind.then(|| args.split_off(1))
}

/// What a `HYPERLINK` field says.
#[derive(Debug, PartialEq)]
pub(crate) struct Hyperlink {
    /// Target, with the bookmark after a `#`.
    pub(crate) url: String,
    /// The tip shown for the link.
    #[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
    pub(crate) title: Option<String>,
}

pub(crate) fn hyperlink(field: &str, cp: u16) -> Option<Hyperlink> {
    let mut args = field_arguments(field, "HYPERLINK", cp)?.into_iter();
    let mut url = None;
    let mut bookmark = None;
    let mut title = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "\\l" => bookmark = args.next(),
            "\\o" => title = args.next(),
            "\\t" => {
                args.next();
            }
            "\\m" | "\\n" => {}
            _ => url = url.or(Some(arg)),
        }
    }
    let url = match (url, bookmark) {
        (url, Some(bookmark)) => format!("{}#{bookmark}", url.unwrap_or_default()),
        (url, None) => url?,
    };
    Some(Hyperlink { url, title })
}

/// The file an `INCLUDEPICTURE` field shows.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn included_picture(field: &str, cp: u16) -> Option<String> {
    field_arguments(field, "INCLUDEPICTURE", cp)?
        .into_iter()
        .find(|arg| !arg.starts_with('\\'))
}

/// A field instruction: words, each followed by an argument to be quoted.
pub(crate) fn field_rtf(parts: &[(&str, &str)]) -> String {
    let instruction: Vec<String> = parts
        .iter()
        .map(|(word, argument)| {
            let quoted = argument.replace('\\', "\\\\").replace('"', "\\\"");
            format!("{word} \"{quoted}\"")
        })
        .collect();
    let mut out = "{\\*\\fldinst ".to_string();
    escape_into(&mut out, &instruction.join(" "));
    out.push('}');
    out
}

/// The field written for a link to `url`.
pub(crate) fn hyperlink_rtf(url: &str, title: Option<&str>) -> String {
    let target = match url.strip_prefix('#') {
        Some(bookmark) => ("HYPERLINK \\l", bookmark),
        None => ("HYPERLINK", url),
    };
    match title {
        Some(title) => field_rtf(&[target, ("\\o", title)]),
        None => field_rtf(&[target]),
    }
}

// ── Table rows ────────────────────────────────────────────────────────────────

/// The row definition in a `{\*\nesttableprops\trowd …\nestrow}` group, in the
/// form of [`TableRow::props`](crate::TableRow::props). `None` if the group does
/// not end a row.
pub(crate) fn nested_row_props(group: &str) -> Option<String> {
    let mut props = String::new();
    let mut ends_row = false;
    for piece in pieces(after_word(inner(group))) {
        match piece {
            Piece::Token(Token::Word { name: "trowd", .. }, _) => props.clear(),
            Piece::Token(
                Token::Word {
                    name: "nestrow", ..
                },
                _,
            ) => ends_row = true,
            Piece::Token(Token::Word { name, param }, _) => props.push_str(&control(name, param)),
            Piece::Token(Token::Newline, _) => {}
            Piece::Token(Token::Text(text), _) if text.iter().all(|b| *b == b' ') => {}
            Piece::Token(_, raw) => push_rtf(&mut props, raw),
            Piece::Group(g) => {
                let _ = write!(props, "{{{g}}}");
            }
        }
    }
    ends_row.then_some(props)
}

/// A cell's part in a range of merged cells, in one direction.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) enum Merge {
    #[default]
    None,
    First,
    Rest,
}

/// What a row definition says about merging one of its cells.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) struct CellDef {
    pub(crate) across: Merge,
    pub(crate) down: Merge,
    /// `\cellxN`
    pub(crate) edge: i32,
}

#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn cell_defs(props: &str) -> Vec<CellDef> {
    let mut defs = Vec::new();
    let mut def = CellDef::default();
    for piece in pieces(props) {
        let Piece::Token(Token::Word { name, param }, _) = piece else {
            continue;
        };
        match name {
            "clmgf" => def.across = Merge::First,
            "clmrg" => def.across = Merge::Rest,
            "clvmgf" => def.down = Merge::First,
            "clvmrg" => def.down = Merge::Rest,
            "cellx" => {
                def.edge = param.unwrap_or(0);
                defs.push(std::mem::take(&mut def));
            }
            _ => {}
        }
    }
    defs
}

/// The definition of a row with these cells.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn row_props(is_header: bool, cells: &[CellDef]) -> String {
    let mut out = String::new();
    if is_header {
        out.push_str("\\trhdr");
    }
    for cell in cells {
        out.push_str(match cell.across {
            Merge::None => "",
            Merge::First => "\\clmgf",
            Merge::Rest => "\\clmrg",
        });
        out.push_str(match cell.down {
            Merge::None => "",
            Merge::First => "\\clvmgf",
            Merge::Rest => "\\clvmrg",
        });
        out.push_str(&control("cellx", Some(cell.edge)));
    }
    out
}

// ── Character properties ──────────────────────────────────────────────────────

/// The background that the control words in `props` give text.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn background(props: &str, colors: &[Color]) -> Option<(u8, u8, u8)> {
    ["highlight", "chcbpat"].iter().find_map(|name| {
        let index = crate::props::word_param(props, name)??;
        colors.get(usize::try_from(index).ok()?)?.rgb
    })
}

/// Whether `props` marks text as deleted, in a document with revision marks.
#[cfg_attr(not(feature = "rescribe"), allow(dead_code))]
pub(crate) fn is_deleted(props: &str) -> bool {
    has_word(props, "deleted")
}

// ── Pictures ──────────────────────────────────────────────────────────────────

/// An image embedded as `{\pict …}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub mime_type: &'static str,
    pub data: Vec<u8>,
}

/// Decodes the picture in the RTF of a [`Inline::Raw`] node: a `{\pict …}`
/// group or the `{\*\shppict …}` around one. `None` for anything else, and for
/// the bitmap formats that are not files of their own.
pub fn picture(rtf: &str) -> Option<Picture> {
    let content = inner(rtf);
    let pict = match crate::words::group_name(rtf) {
        "pict" => content,
        "shppict" => named_groups(content).find(|(name, _)| *name == "pict")?.1,
        _ => return None,
    };
    let mut mime_type = None;
    let mut data = Vec::new();
    let mut high = None;
    for piece in pieces(pict) {
        match piece {
            Piece::Token(Token::Word { name, .. }, _) => match name {
                "pngblip" => mime_type = Some("image/png"),
                "jpegblip" => mime_type = Some("image/jpeg"),
                "emfblip" => mime_type = Some("image/emf"),
                "wmetafile" => mime_type = Some("image/wmf"),
                _ => {}
            },
            Piece::Token(Token::Text(text), _) => {
                for digit in text.iter().filter_map(|b| (*b as char).to_digit(16)) {
                    match high.take() {
                        Some(h) => data.push(h << 4 | digit as u8),
                        None => high = Some(digit as u8),
                    }
                }
            }
            _ => {}
        }
    }
    Some(Picture {
        mime_type: mime_type?,
        data,
    })
}

/// Width and height of a PNG or JPEG image in pixels, from its header.
fn pixel_size(data: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize, len: usize| {
        let bytes = data.get(at..at + len)?;
        Some(bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    };
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be(16, 4)?, be(20, 4)?));
    }
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        match (*data.get(at)?, *data.get(at + 1)?) {
            // Fill bytes.
            (0xFF, 0xFF) => at += 1,
            // The frame headers. C4, C8 and CC are other segments.
            (0xFF, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) => {
                return Some((be(at + 7, 2)?, be(at + 5, 2)?));
            }
            (0xFF, _) => at += 2 + usize::try_from(be(at + 2, 2)?).ok()?,
            _ => return None,
        }
    }
}

/// The RTF of an embedded PNG or JPEG image, or `None` for other types.
///
/// `width` and `height` are the size to show it at, in twips.
pub fn picture_rtf(
    mime_type: &str,
    data: &[u8],
    width: Option<i32>,
    height: Option<i32>,
) -> Option<String> {
    let blip = match mime_type {
        "image/png" => "pngblip",
        "image/jpeg" => "jpegblip",
        _ => return None,
    };
    let mut out = format!("{{\\pict\\{blip}");
    if let Some((w, h)) = pixel_size(data) {
        let _ = write!(out, "\\picw{w}\\pich{h}");
    }
    for (word, size) in [("picwgoal", width), ("pichgoal", height)] {
        if size.is_some() {
            out.push_str(&control(word, size));
        }
    }
    if needs_delimiter(&out) {
        out.push(' ');
    }
    for byte in data {
        let _ = write!(out, "{byte:02x}");
    }
    out.push('}');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_in_both_notations() {
        let group = r"{\fonttbl{\f0\froman\fcharset238{\*\panose 0202} Ari\'b9l;}\f3\fnil Mono;}";
        let (fonts, incomplete) = parse_font_table(group, 1252);
        assert!(!incomplete);
        assert_eq!(fonts.len(), 2);
        assert_eq!(fonts[0].name, "Ariąl");
        assert_eq!(fonts[0].props, r"\froman\fcharset238{\*\panose 0202}");
        assert_eq!((fonts[1].index, fonts[1].name.as_str()), (3, "Mono"));
        assert_eq!(parse_font_table(&font_table_rtf(&fonts), 1252).0, fonts);
    }

    #[test]
    fn east_asian_font_names() {
        let group = r"{\fonttbl{\f0\fcharset134 \'cb\'ce\'cc\'e5;}{\f1\fcharset130 \'88\'61x;}}";
        let (fonts, _) = parse_font_table(group, 1252);
        #[cfg(feature = "encoding")]
        assert_eq!(
            (fonts[0].name.as_str(), fonts[0].raw_name.as_str()),
            ("宋体", "")
        );
        #[cfg(not(feature = "encoding"))]
        assert_eq!(fonts[0].raw_name, r"\'cb\'ce\'cc\'e5");
        // There is no table for Johab, so the name stays as it is.
        assert_eq!(fonts[1].raw_name, r"\'88\'61x");
        assert_eq!(parse_font_table(&font_table_rtf(&fonts), 1252).0, fonts);
    }

    #[test]
    fn font_code_pages() {
        for (props, expected) in [
            (r"\fcharset0", Some(1252)),
            (r"\fcharset1", None),
            (r"\fcharset2", Some(42)),
            (r"\fcharset89", Some(10007)),
            (r"\fcharset204\cpg1250", Some(1250)),
            (r"\froman", None),
        ] {
            assert_eq!(font_codepage(props), expected, "{props}");
        }
    }

    #[test]
    fn information_fields() {
        let info = |prolog: &str| parse_info(prolog, document_codepage(prolog)).0;
        for (prolog, title) in [
            (r"\ansi{\info{\upr{\title x}{\*\ud{\title \u1103?}}}}", "я"),
            (r"\ansi{\info{\upr{\title x}}}", "x"),
            (r"\mac{\info{\title \'8e}}", "é"),
            (r"\pc{\info{\title \'82}}", "é"),
            (r"\ansi\ansicpg1251{\info{\title \'ff}}", "я"),
            (r"\ansi\ansicpg65001{\info{\title \'d1\'8f}}", "я"),
        ] {
            assert_eq!(info(prolog), [("title".into(), title.into())], "{prolog}");
        }
    }

    #[test]
    fn row_definitions() {
        let group =
            r"{\*\nesttableprops\trowd \trgaph9 \clmgf\cellx5 \clmrg\clvmgf\cellx9\nestrow}";
        let props = nested_row_props(group).unwrap();
        assert_eq!(props, r"\trgaph9\clmgf\cellx5\clmrg\clvmgf\cellx9");
        let defs = cell_defs(&props);
        assert_eq!((defs[0].across, defs[0].edge), (Merge::First, 5));
        assert_eq!((defs[1].across, defs[1].down), (Merge::Rest, Merge::First));
        assert_eq!(
            row_props(true, &defs),
            r"\trhdr\clmgf\cellx5\clmrg\clvmgf\cellx9"
        );
        assert_eq!(nested_row_props(r"{\*\nesttableprops\trowd}"), None);
    }

    #[test]
    fn auto_colors_keep_their_place() {
        let colors = parse_color_table(r"{\colortbl;;\red1\green2\blue3\ctint5;}");
        assert_eq!(colors.len(), 3);
        assert_eq!(colors[1].rgb, None);
        assert_eq!(colors[2].rgb, Some((1, 2, 3)));
        assert_eq!(parse_color_table(&color_table_rtf(&colors)), colors);
    }

    #[test]
    fn stray_content_in_color_table_is_kept() {
        let colors = parse_color_table(r"{\colortbl;\red0\green128\blue0;@{\f1 lost?}\par}");
        assert!(colors[2].props.contains("lost?"));
        assert_eq!(parse_color_table(&color_table_rtf(&colors)), colors);
    }

    #[test]
    fn hyperlinks() {
        for (field, url) in [
            (r#"{\*\fldinst HYPERLINK "http://a/b"}"#, "http://a/b"),
            (r#"{\*\fldinst{HYPERLINK \\l "bm" \\o "tip"}}"#, "#bm"),
            (r#"{\*\fldinst hyperlink http://a \\l x}"#, "http://a#x"),
        ] {
            assert_eq!(hyperlink(field, 1252).unwrap().url, url);
        }
        for url in ["http://a/{b}?c=\"d\\e", "#mark"] {
            for title in [None, Some("a \"tip\"")] {
                let link = hyperlink(&hyperlink_rtf(url, title), 1252).unwrap();
                assert_eq!((link.url.as_str(), link.title.as_deref()), (url, title));
            }
        }
        assert_eq!(hyperlink(r"{\*\fldinst PAGE}", 1252), None);
        let cyrillic = hyperlink(r"{\*\fldinst HYPERLINK \'ff}", 1251).unwrap();
        assert_eq!(cyrillic.url, "я");
    }

    #[test]
    fn pictures() {
        let rtf = picture_rtf("image/png", &[0x89, 0x50], None, None).unwrap();
        let expected = Picture {
            mime_type: "image/png",
            data: vec![0x89, 0x50],
        };
        assert_eq!(picture(&rtf), Some(expected.clone()));
        assert_eq!(picture(&format!("{{\\*\\shppict{rtf}}}")), Some(expected));
        assert_eq!(picture(&format!("{{\\nonshppict{rtf}}}")), None);
    }

    #[test]
    fn pictures_state_their_size() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\x02";
        let rtf = picture_rtf("image/png", png, Some(720), None).unwrap();
        assert!(
            rtf.starts_with(r"{\pict\pngblip\picw256\pich2\picwgoal720 8950"),
            "{rtf}"
        );
        let jpeg = b"\xFF\xD8\xFF\xE0\0\x04xx\xFF\xC0\0\x0B\x08\0\x03\0\x05";
        let rtf = picture_rtf("image/jpeg", jpeg, None, None).unwrap();
        assert!(
            rtf.starts_with(r"{\pict\jpegblip\picw5\pich3 ffd8"),
            "{rtf}"
        );
    }
}
